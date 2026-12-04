//! A change that is refused leaves the volume byte for byte as it was, and
//! no change writes or frees what another file or the filesystem holds.
//!
//! Every test compares the whole image before and after.

use super::*;
use crate::features::FsFlavor;

const BS: u64 = 4096;

pub(super) struct Image(Mutex<Vec<u8>>);

impl Image {
    pub(super) fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
}

impl BlockDevice for Image {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let bytes = self.0.lock().unwrap();
        let at = offset as usize;
        buf.copy_from_slice(bytes.get(at..at + buf.len()).ok_or(Error::OutOfBounds)?);
        Ok(())
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        let mut bytes = self.0.lock().unwrap();
        let at = offset as usize;
        bytes
            .get_mut(at..at + buf.len())
            .ok_or(Error::OutOfBounds)?
            .copy_from_slice(buf);
        Ok(())
    }
    fn size_bytes(&self) -> u64 {
        self.0.lock().unwrap().len() as u64
    }
    fn is_writable(&self) -> bool {
        true
    }
}

/// An ext4 volume of `volume` bytes on a device of `device` bytes.
fn formatted(volume: u64, device: u64) -> Arc<Image> {
    let dev = Arc::new(Image(Mutex::new(vec![0; device as usize])));
    crate::mkfs::format_filesystem_with_flavor(
        dev.as_ref(),
        None,
        Some([7; 16]),
        volume,
        BS as u32,
        FsFlavor::Ext4,
    )
    .unwrap();
    dev
}

fn volume() -> Arc<Image> {
    formatted(16 << 20, 16 << 20)
}

fn mount(dev: &Arc<Image>) -> Filesystem {
    Filesystem::mount(dev.clone()).unwrap()
}

/// Makes a 16 MiB volume on a device of that many bytes.
type Make = fn(u64) -> Arc<Image>;

/// Run a test on a volume without a journal, then on one with.
fn on_both(test: fn(Make)) {
    test(|device| formatted(16 << 20, device));
    test(|device| with_journal(formatted(16 << 20, device)));
}

/// `change` is refused, and the image afterwards is the image before.
fn refused<T>(dev: &Arc<Image>, what: &str, change: impl FnOnce(&Filesystem) -> Result<T>) {
    let before = dev.bytes();
    let fs = mount(dev);
    let answer = change(&fs);
    drop(fs);
    let after = dev.bytes();
    let changed = before.iter().zip(&after).position(|(a, b)| a != b);
    assert!(
        answer.is_err() && changed.is_none(),
        "{what}: refused: {}; first changed byte: {changed:?}",
        answer.is_err()
    );
}

/// A device that records the offset of every read.
struct Reads(Arc<Image>, Mutex<Vec<u64>>);
impl BlockDevice for Reads {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.1.lock().unwrap().push(offset);
        self.0.read_at(offset, buf)
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        self.0.write_at(offset, buf)
    }
    fn size_bytes(&self) -> u64 {
        self.0.size_bytes()
    }
    fn is_writable(&self) -> bool {
        true
    }
}

/// Rewrite the raw inode, its checksum made right again.
fn edit_inode(dev: &Arc<Image>, ino: u32, edit: impl FnOnce(&mut [u8])) {
    let fs = mount(dev);
    let mut raw = fs.read_inode_raw(ino).unwrap();
    edit(&mut raw);
    let generation = Inode::parse(&raw).unwrap().generation;
    fs.finalize_inode_raw(ino, generation, &mut raw).unwrap();
    fs.write_inode_raw(ino, &raw).unwrap();
}

/// `/f`, two blocks long, whose one extent is made to start at `block`.
fn file_over(dev: &Arc<Image>, block: u64) -> u32 {
    let ino = {
        let fs = mount(dev);
        let ino = fs.apply_create("/f", 0o644).unwrap();
        fs.apply_pwrite("/f", 0, &[1; 2 * BS as usize]).unwrap();
        fs.apply_create("/g", 0o644).unwrap();
        ino
    };
    edit_inode(dev, ino, |raw| {
        raw[0x28 + 12 + 6..0x28 + 12 + 8].copy_from_slice(&((block >> 32) as u16).to_le_bytes());
        raw[0x28 + 12 + 8..0x28 + 12 + 12].copy_from_slice(&(block as u32).to_le_bytes());
    });
    ino
}

/// The places a file's blocks can never be: each kind of system block.
fn system_blocks(dev: &Arc<Image>) -> Vec<(&'static str, u64)> {
    let fs = mount(dev);
    let mut blocks = vec![
        ("superblock", 0),
        ("descriptors", 1),
        ("block bitmap", fs.groups[0].block_bitmap),
        ("inode bitmap", fs.groups[0].inode_bitmap),
        ("inode table", fs.groups[0].inode_table),
    ];
    if let Some(journal) = &fs.journal {
        let journal = journal.lock().unwrap();
        let held = journal.blocks();
        blocks.push(("journal's first block", held[0]));
        blocks.push(("journal's last two blocks", held[held.len() - 2]));
    }
    blocks
}

#[test]
fn freeing_a_file_over_system_blocks_changes_nothing() {
    on_both(freeing_a_file_over_system_blocks_changes_nothing_on);
}

fn freeing_a_file_over_system_blocks_changes_nothing_on(make: Make) {
    let blocks = system_blocks(&make(16 << 20));
    for (kind, block) in blocks {
        let dev = make(16 << 20);
        let ino = file_over(&dev, block);
        refused(&dev, &format!("{kind}: unlink"), |fs| fs.apply_unlink("/f"));
        refused(&dev, &format!("{kind}: truncate"), |fs| {
            fs.apply_truncate_ino(ino, 0)
        });
        refused(&dev, &format!("{kind}: replace"), |fs| {
            fs.apply_replace_file_content("/f", b"new")
        });
        refused(&dev, &format!("{kind}: rename over"), |fs| {
            fs.apply_rename("/g", "/f", true)
        });
        refused(&dev, &format!("{kind}: punch"), |fs| {
            fs.apply_fallocate_punch_hole(ino, 0, BS)
        });
    }
}

#[test]
fn writing_into_a_file_over_system_blocks_changes_nothing() {
    on_both(writing_into_a_file_over_system_blocks_changes_nothing_on);
}

fn writing_into_a_file_over_system_blocks_changes_nothing_on(make: Make) {
    let mut blocks = system_blocks(&make(17 << 20));
    blocks.push(("past the volume", (16 << 20) / BS));
    for (kind, block) in blocks {
        let dev = make(17 << 20);
        let ino = file_over(&dev, block);
        refused(&dev, &format!("{kind}: pwrite"), |fs| {
            fs.apply_pwrite("/f", 10, b"damage")
        });
        refused(&dev, &format!("{kind}: truncate tail"), |fs| {
            fs.apply_truncate_ino(ino, 2 * BS - 10)
        });
        refused(&dev, &format!("{kind}: punch edge"), |fs| {
            fs.apply_fallocate_punch_hole(ino, 100, 100)
        });
    }
}

/// Clear every bit of group 0's block or inode bitmap past `from`, and make
/// its checksum right again when `restamp`.
fn clear_bitmap(dev: &Arc<Image>, inodes: bool, from: usize, restamp: bool) {
    let fs = mount(dev);
    let mut buf = BlockBuffer::new(BS as u32);
    let block = if inodes {
        fs.groups[0].inode_bitmap
    } else {
        fs.groups[0].block_bitmap
    };
    let bitmap = buf.get_mut(&fs, block).unwrap();
    for bit in from..from + 64 {
        bitmap[bit / 8] &= !(1 << (bit % 8));
    }
    if restamp {
        fs.buffer_refresh_bitmap_csum(&mut buf, 0, inodes).unwrap();
    }
    fs.commit_block_buffer(buf).unwrap();
}

#[test]
fn a_system_block_the_bitmap_calls_free_is_not_allocated() {
    on_both(a_system_block_the_bitmap_calls_free_is_not_allocated_on);
}

fn a_system_block_the_bitmap_calls_free_is_not_allocated_on(make: Make) {
    let dev = make(16 << 20);
    {
        let fs = mount(&dev);
        fs.apply_create("/f", 0o644).unwrap();
    }
    let table = mount(&dev).groups[0].inode_table as usize;
    clear_bitmap(&dev, false, table, true);
    refused(&dev, "write", |fs| {
        fs.apply_replace_file_content("/f", &[9; BS as usize])
    });
    refused(&dev, "pwrite", |fs| {
        fs.apply_pwrite("/f", 0, &[9; BS as usize])
    });
    refused(&dev, "mkdir", |fs| fs.apply_mkdir("/d", 0o755));
    refused(&dev, "symlink", |fs| {
        fs.apply_symlink(&"t".repeat(100), "/s")
    });
}

#[test]
fn a_bitmap_that_fails_its_checksum_is_not_changed() {
    on_both(a_bitmap_that_fails_its_checksum_is_not_changed_on);
}

fn a_bitmap_that_fails_its_checksum_is_not_changed_on(make: Make) {
    let dev = make(16 << 20);
    let data = {
        let fs = mount(&dev);
        let ino = fs.apply_create("/f", 0o644).unwrap();
        fs.apply_pwrite("/f", 0, &[1; 8 * BS as usize]).unwrap();
        fs.apply_create("/empty", 0o644).unwrap();
        let (inode, _) = fs.read_inode_verified(ino).unwrap();
        fs.map_inode_logical(&inode, 0).unwrap().unwrap()
    };
    clear_bitmap(&dev, false, data as usize, false);
    refused(&dev, "a new file's blocks", |fs| {
        fs.apply_pwrite("/empty", 0, &[9; 8 * BS as usize])
    });
    refused(&dev, "unlink", |fs| fs.apply_unlink("/f"));

    let dev = make(16 << 20);
    mount(&dev).apply_create("/f", 0o644).unwrap();
    clear_bitmap(&dev, true, 10, false);
    refused(&dev, "a new file's inode", |fs| {
        fs.apply_create("/h", 0o644)
    });
}

#[test]
fn an_inode_in_use_that_the_bitmap_calls_free_is_not_given_out() {
    on_both(an_inode_in_use_that_the_bitmap_calls_free_is_not_given_out_on);
}

fn an_inode_in_use_that_the_bitmap_calls_free_is_not_given_out_on(make: Make) {
    let dev = make(16 << 20);
    mount(&dev).apply_create("/f", 0o644).unwrap();
    clear_bitmap(&dev, true, 10, true);
    refused(&dev, "create", |fs| fs.apply_create("/h", 0o644));
    refused(&dev, "mkdir", |fs| fs.apply_mkdir("/h", 0o755));
    refused(&dev, "symlink", |fs| fs.apply_symlink("t", "/h"));
}

#[test]
fn a_name_for_a_reserved_or_free_inode_changes_nothing() {
    on_both(a_name_for_a_reserved_or_free_inode_changes_nothing_on);
}

fn a_name_for_a_reserved_or_free_inode_changes_nothing_on(make: Make) {
    // A reserved inode (8, the journal's, or 3 where there is a journal) as
    // a regular file with data; then the same file with its inode-bitmap bit
    // clear.
    let reserved = match mount(&make(16 << 20)).journal {
        Some(_) => 3u32,
        None => 8,
    };
    for (kind, to) in [("reserved", reserved), ("free", 0)] {
        let dev = make(16 << 20);
        let ino = {
            let fs = mount(&dev);
            let ino = fs.apply_create("/f", 0o644).unwrap();
            fs.apply_pwrite("/f", 0, &[1; 4 * BS as usize]).unwrap();
            fs.apply_create("/g", 0o644).unwrap();
            if to == 0 {
                let mut buf = BlockBuffer::new(BS as u32);
                fs.buffer_free_inode_slot(&mut buf, ino).unwrap();
                fs.commit_block_buffer(buf).unwrap();
                ino
            } else {
                let raw = fs.read_inode_raw(ino).unwrap();
                let mut copy = raw.clone();
                let generation = Inode::parse(&raw).unwrap().generation;
                fs.finalize_inode_raw(to, generation, &mut copy).unwrap();
                fs.write_inode_raw(to, &copy).unwrap();
                let (root, _) = fs.read_inode_verified(2).unwrap();
                let mut buf = BlockBuffer::new(BS as u32);
                fs.buffer_remove_dir_entry(&mut buf, 2, &root, b"f")
                    .unwrap();
                fs.buffer_add_dir_entry_inplace(
                    &mut buf,
                    2,
                    &root,
                    b"f",
                    to,
                    crate::dir::DirEntryType::RegFile,
                )
                .unwrap();
                fs.commit_block_buffer(buf).unwrap();
                to
            }
        };
        refused(&dev, &format!("{kind}: rename over"), |fs| {
            fs.apply_rename("/g", "/f", true)
        });
        refused(&dev, &format!("{kind}: replace"), |fs| {
            fs.apply_replace_file_content("/f", b"new")
        });
        refused(&dev, &format!("{kind}: setxattr"), |fs| {
            fs.apply_setxattr("/f", "user.a", b"v")
        });
        refused(&dev, &format!("{kind}: set flags"), |fs| {
            let (inode, _) = fs.read_inode_verified(ino)?;
            fs.apply_set_flags("/f", inode.flags | 0x40)
        });
        refused(&dev, &format!("{kind}: punch"), |fs| {
            fs.apply_fallocate_punch_hole(ino, 0, BS)
        });
        refused(&dev, &format!("{kind}: preallocate"), |fs| {
            fs.apply_fallocate_keep_size(ino, 8 * BS, BS)
        });
        refused(&dev, &format!("{kind}: shrink"), |fs| {
            fs.apply_truncate_shrink(ino, 0)
        });
        refused(&dev, &format!("{kind}: grow"), |fs| {
            fs.apply_truncate_grow(ino, 100 * BS)
        });
    }
}

/// `/f` with six extents, so its tree has a leaf outside the inode.
fn deep_file(dev: &Arc<Image>) -> (u32, u64) {
    let fs = mount(dev);
    let ino = fs.apply_create("/f", 0o644).unwrap();
    for block in 0..6 {
        fs.apply_pwrite("/f", block * 2 * BS, &[1; BS as usize])
            .unwrap();
    }
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let (_, nodes) =
        crate::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), BS as u32).unwrap();
    assert_eq!(nodes.len(), 1);
    (ino, nodes[0])
}

#[test]
fn an_extent_node_that_fails_its_checksum_is_not_followed() {
    on_both(an_extent_node_that_fails_its_checksum_is_not_followed_on);
}

fn an_extent_node_that_fails_its_checksum_is_not_followed_on(make: Make) {
    let dev = make(16 << 20);
    let (ino, node) = deep_file(&dev);
    // The first extent's block becomes another file's.
    let other = {
        let fs = mount(&dev);
        let other = fs.apply_create("/other", 0o644).unwrap();
        fs.apply_pwrite("/other", 0, &[5; BS as usize]).unwrap();
        let (inode, _) = fs.read_inode_verified(other).unwrap();
        fs.map_inode_logical(&inode, 0).unwrap().unwrap()
    };
    dev.write_at(node * BS + 12 + 8, &(other as u32).to_le_bytes())
        .unwrap();
    refused(&dev, "pwrite", |fs| fs.apply_pwrite("/f", 0, b"damage"));
    refused(&dev, "punch whole block", |fs| {
        fs.apply_fallocate_punch_hole(ino, 0, BS)
    });
    refused(&dev, "punch part of a block", |fs| {
        fs.apply_fallocate_punch_hole(ino, 1, 10)
    });
    refused(&dev, "preallocate", |fs| {
        fs.apply_fallocate_keep_size(ino, BS, BS)
    });
}

#[test]
fn a_zero_range_that_is_refused_keeps_the_data() {
    on_both(a_zero_range_that_is_refused_keeps_the_data_on);
}

fn a_zero_range_that_is_refused_keeps_the_data_on(make: Make) {
    // One 2-block file, and every free run one block long.
    let dev = make(16 << 20);
    let ino = {
        let fs = mount(&dev);
        let ino = fs.apply_create("/f", 0o644).unwrap();
        fs.apply_pwrite("/f", 0, &[1; 2 * BS as usize]).unwrap();
        fs.apply_create("/fill", 0o644).unwrap();
        fill(&fs, "/fill");
        ino
    };
    // The range holds a hole past the two blocks, and no block is free for it.
    refused(&dev, "zero range over a hole on a full volume", |fs| {
        fs.apply_fallocate_zero_range(ino, 0, 8 * BS)
    });
}

#[test]
fn a_zero_range_longer_than_one_extent_is_done_whole() {
    let dev = formatted(192 << 20, 192 << 20);
    let fs = mount(&dev);
    let ino = fs.apply_create("/f", 0o644).unwrap();
    fs.apply_pwrite("/f", 0, &[1; 3 * BS as usize]).unwrap();
    let blocks = 33_000;
    fs.apply_fallocate_zero_range(ino, 0, blocks * BS).unwrap();
    let mut out = vec![9; 3 * BS as usize];
    fs.read_ino(ino, 0, &mut out).unwrap();
    assert!(out.iter().all(|b| *b == 0));
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let runs = fs.extent_tree_runs(ino, &inode).unwrap();
    let held: u64 = runs.iter().map(|r| r.1).sum();
    assert!(held >= blocks, "{held} blocks for {blocks}");
    assert_eq!(inode.blocks, held * BS / 512);
}

/// Grow `path` until the volume has no free block.
fn fill(fs: &Filesystem, path: &str) {
    let mut at = 0;
    let mut step = 1 << 20;
    while step >= BS {
        match fs.apply_pwrite(path, at, &vec![3; step as usize]) {
            Ok(_) => at += step,
            Err(_) => step /= 2,
        }
    }
}

#[test]
fn a_write_longer_than_one_commit_that_does_not_fit_changes_nothing() {
    let dev = formatted(64 << 20, 64 << 20);
    {
        let fs = mount(&dev);
        fs.apply_create("/f", 0o644).unwrap();
        fs.apply_pwrite("/f", 0, &[1; 3 * BS as usize]).unwrap();
    }
    refused(&dev, "pwrite", |fs| {
        fs.apply_pwrite("/f", 10, &vec![9; 100 << 20])
    });
    // One that fits is written whole.
    let fs = mount(&dev);
    let data: Vec<u8> = (0..40u32 << 20).map(|n| (n / 4096) as u8).collect();
    fs.apply_pwrite("/f", 10, &data).unwrap();
    let ino = fs.lookup_path_bytes(b"/f").unwrap();
    let mut out = vec![0; data.len()];
    fs.read_ino(ino, 10, &mut out).unwrap();
    assert!(out == data);
}

/// What the transaction already makes whole: nothing here needs a fix.
#[test]
fn operations_on_a_full_volume_are_refused_whole() {
    let dev = volume();
    {
        let fs = mount(&dev);
        fs.apply_create("/f", 0o644).unwrap();
        fs.apply_create("/g", 0o644).unwrap();
        fs.apply_create("/fill", 0o644).unwrap();
        fs.apply_mkdir("/dir", 0o755).unwrap();
        // /dir's one block ends with no room for a long name.
        let mut n = 0;
        while n < 15 {
            fs.apply_create(&format!("/dir/{n:0>250}"), 0o644).unwrap();
            n += 1;
        }
        fill(&fs, "/fill");
    }
    let long = "x".repeat(250);
    refused(&dev, "create in a full directory", |fs| {
        fs.apply_create(&format!("/dir/{long}"), 0o644)
    });
    refused(&dev, "link in a full directory", |fs| {
        fs.apply_link("/f", &format!("/dir/{long}"))
    });
    refused(&dev, "rename into a full directory", |fs| {
        fs.apply_rename("/f", &format!("/dir/{long}"), false)
    });
    refused(&dev, "mkdir", |fs| fs.apply_mkdir("/d", 0o755));
    refused(&dev, "long symlink", |fs| {
        fs.apply_symlink(&"t".repeat(100), "/s")
    });
    refused(&dev, "xattr block", |fs| {
        fs.apply_setxattr("/f", "user.big", &[1; 2000])
    });
    refused(&dev, "xattr larger than a block", |fs| {
        fs.apply_setxattr("/f", "user.big", &[1; 5000])
    });
    refused(&dev, "write", |fs| {
        fs.apply_replace_file_content("/f", &[1; 5000])
    });
    refused(&dev, "replace of the file that fills it", |fs| {
        fs.apply_replace_file_content("/fill", &vec![1; 17 << 20])
    });
    refused(&dev, "pwrite", |fs| fs.apply_pwrite("/f", 0, &[1; 5000]));
    refused(&dev, "preallocate", |fs| {
        fs.apply_fallocate_keep_size(fs.lookup_path_bytes(b"/f")?, 0, BS)
    });
}

#[test]
fn operations_without_a_free_inode_or_link_are_refused_whole() {
    let dev = volume();
    let ino = {
        let fs = mount(&dev);
        let ino = fs.apply_create("/f", 0o644).unwrap();
        fs.apply_mkdir("/d", 0o755).unwrap();
        for n in 0.. {
            if fs.apply_create(&format!("/d/{n}"), 0o644).is_err() {
                break;
            }
        }
        ino
    };
    refused(&dev, "create", |fs| fs.apply_create("/n", 0o644));
    refused(&dev, "mkdir", |fs| fs.apply_mkdir("/n", 0o755));
    refused(&dev, "symlink", |fs| fs.apply_symlink("t", "/n"));
    edit_inode(&dev, ino, |raw| {
        raw[0x1A..0x1C].copy_from_slice(&MAX_LINKS.to_le_bytes())
    });
    refused(&dev, "link", |fs| fs.apply_link("/f", "/n"));
}

/// A damaged directory block, found after other blocks were staged.
#[test]
fn a_directory_that_cannot_grow_or_be_read_is_refused_whole() {
    let dev = volume();
    let phys = {
        let fs = mount(&dev);
        fs.apply_create("/f", 0o644).unwrap();
        let dir = fs.apply_mkdir("/d", 0o755).unwrap();
        let (inode, _) = fs.read_inode_verified(dir).unwrap();
        fs.map_inode_logical(&inode, 0).unwrap().unwrap()
    };
    dev.write_at(phys * BS + 30, &[0xFF; 8]).unwrap();
    refused(&dev, "create", |fs| fs.apply_create("/d/n", 0o644));
    refused(&dev, "rename", |fs| fs.apply_rename("/f", "/d/n", false));
    refused(&dev, "rmdir", |fs| fs.apply_rmdir("/d"));
}

/// An ext4 volume with a journal in inode 8, as `mke2fs -j` lays one out.
fn journaled() -> Arc<Image> {
    with_journal(volume())
}

fn with_journal(dev: Arc<Image>) -> Arc<Image> {
    let fs = mount(&dev);
    let blocks = 1024u64;
    let ino = fs.apply_create("/j", 0o600).unwrap();
    fs.apply_pwrite("/j", 0, &vec![0; (blocks * BS) as usize])
        .unwrap();
    let (inode, mut raw) = fs.read_inode_verified(ino).unwrap();
    let first = fs.map_inode_logical(&inode, 0).unwrap().unwrap();
    fs.finalize_inode_raw(8, inode.generation, &mut raw)
        .unwrap();
    fs.write_inode_raw(8, &raw).unwrap();
    let (root, _) = fs.read_inode_verified(2).unwrap();
    let mut buf = BlockBuffer::new(BS as u32);
    fs.buffer_remove_dir_entry(&mut buf, 2, &root, b"j")
        .unwrap();
    fs.buffer_free_inode_slot(&mut buf, ino).unwrap();
    let empty = vec![0; raw.len()];
    fs.buffer_write_inode(&mut buf, ino, &empty).unwrap();
    fs.commit_block_buffer(buf).unwrap();
    let journal = crate::mkfs::build_jbd2_superblock(BS as u32, blocks as u32, &[7; 16]);
    dev.write_at(first * BS, &journal).unwrap();
    fs.write_superblock_with(|sb| {
        sb[0x5C] |= 4;
        sb[0xE0..0xE4].copy_from_slice(&8u32.to_le_bytes());
    })
    .unwrap();
    drop(fs);
    assert!(mount(&dev).journal.is_some());
    dev
}

/// `/keep` and an orphan beside it, and `/keep`'s bits cleared in the block
/// bitmap, its checksum left as it was. With `truncated` the orphan still
/// has its link, and blocks past its size.
fn orphan_beside_a_damaged_bitmap(dev: &Arc<Image>, truncated: bool) -> (u32, u32, Vec<u8>) {
    let (keep, orphan, at) = {
        let fs = mount(dev);
        let keep = fs.apply_create("/keep", 0o644).unwrap();
        fs.apply_pwrite("/keep", 0, &[1; 64 * BS as usize]).unwrap();
        let orphan = fs.apply_create("/orphan", 0o644).unwrap();
        fs.apply_pwrite("/orphan", 0, &[2; 4 * BS as usize])
            .unwrap();
        let (inode, _) = fs.read_inode_verified(keep).unwrap();
        (keep, orphan, fs.map_inode_logical(&inode, 0).unwrap())
    };
    edit_inode(dev, orphan, |raw| {
        if truncated {
            raw[4..8].copy_from_slice(&(BS as u32).to_le_bytes());
        } else {
            raw[0x1A..0x1C].fill(0);
        }
    });
    clear_bitmap(dev, false, at.unwrap() as usize, false);
    let fs = mount(dev);
    let mut buf = BlockBuffer::new(BS as u32);
    fs.buffer_patch_sb_last_orphan(&mut buf, orphan).unwrap();
    fs.commit_block_buffer(buf).unwrap();
    (keep, orphan, fs.read_inode_raw(orphan).unwrap())
}

#[test]
fn orphan_recovery_leaves_a_damaged_bitmap_and_the_orphan_alone() {
    for (kind, make) in [
        ("journal", journaled as fn() -> Arc<Image>),
        ("no journal", volume),
    ] {
        for truncated in [false, true] {
            let what = format!("{kind}, truncated {truncated}");
            let dev = make();
            let (keep, orphan, before) = orphan_beside_a_damaged_bitmap(&dev, truncated);
            let fs = mount(&dev);
            assert_eq!(fs.sb.last_orphan, orphan, "{what}: the orphan stays");
            assert!(
                fs.read_inode_raw(orphan).unwrap() == before,
                "{what}: inode"
            );
            assert!(
                fs.verify_bitmap(&BlockBuffer::new(BS as u32), 0, false)
                    .is_err(),
                "{what}: the damaged bitmap was given a good checksum"
            );
            fs.apply_create("/new", 0o644).unwrap();
            assert!(
                fs.apply_pwrite("/new", 0, &[9; 64 * BS as usize]).is_err(),
                "{what}: write"
            );
            let mut out = vec![0; 64 * BS as usize];
            fs.read_ino(keep, 0, &mut out).unwrap();
            assert!(out.iter().all(|b| *b == 1), "{what}: /keep overwritten");
        }
    }
}

/// A device that refuses every write after the next `left`.
struct Cut {
    image: Arc<Image>,
    left: std::sync::atomic::AtomicUsize,
}

impl BlockDevice for Cut {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.image.read_at(offset, buf)
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        use std::sync::atomic::Ordering::SeqCst;
        self.left
            .fetch_update(SeqCst, SeqCst, |left| left.checked_sub(1))
            .map_err(|_| Error::OutOfBounds)?;
        self.image.write_at(offset, buf)
    }
    fn size_bytes(&self) -> u64 {
        self.image.size_bytes()
    }
    fn is_writable(&self) -> bool {
        true
    }
}

/// A copy of `dev`'s image, and the most writes `change` makes on it: the
/// device is cut after each, and `after` sees what is left.
fn cut_after_each_write(
    dev: &Arc<Image>,
    change: impl Fn(&Arc<Cut>) -> Result<()>,
    mut after: impl FnMut(usize, &Arc<Image>),
) {
    for left in 0.. {
        let image = Arc::new(Image(Mutex::new(dev.bytes())));
        let cut = Arc::new(Cut {
            image: image.clone(),
            left: left.into(),
        });
        if change(&cut).is_ok() {
            assert!(left > 2, "the change made {left} writes");
            return;
        }
        after(left, &image);
    }
}

#[test]
fn a_recovery_cut_short_without_a_journal_is_finished_by_the_next_mount() {
    for truncated in [false, true] {
        let dev = volume();
        let (_, orphan, _) = orphan_beside_a_damaged_bitmap(&dev, truncated);
        // The bits are put back: only the cut differs from a sound volume.
        {
            let (bitmap, first) = {
                let fs = Filesystem::mount(Arc::new(Cut {
                    image: Arc::new(Image(Mutex::new(dev.bytes()))),
                    left: usize::MAX.into(),
                }))
                .unwrap();
                let (inode, _) = fs.read_inode_verified(orphan).unwrap();
                let at = fs.map_inode_logical(&inode, 0).unwrap().unwrap();
                (fs.groups[0].block_bitmap, at as usize - 64)
            };
            let mut bytes = vec![0; BS as usize];
            dev.read_at(bitmap * BS, &mut bytes).unwrap();
            for bit in first..first + 64 {
                bytes[bit / 8] |= 1 << (bit % 8);
            }
            dev.write_at(bitmap * BS, &bytes).unwrap();
        }
        cut_after_each_write(
            &dev,
            |cut| Filesystem::mount(cut.clone()).map(drop),
            |left, image| {
                drop(Filesystem::mount(image.clone()).unwrap());
                let fs = mount(image);
                assert_eq!(fs.sb.last_orphan, 0, "{truncated}, {left} writes");
                for inodes in [false, true] {
                    assert!(
                        fs.verify_bitmap(&BlockBuffer::new(BS as u32), 0, inodes)
                            .is_ok(),
                        "{truncated}, {left} writes: bitmap"
                    );
                }
            },
        );
    }
}

/// A file's whole contents, and its extents and tree nodes counted.
fn contents(fs: &Filesystem, ino: u32, len: u64) -> (Vec<u8>, usize, usize) {
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let runs = fs.extent_tree_runs(ino, &inode).unwrap();
    let held: u64 = runs.iter().map(|run| run.1).sum();
    assert_eq!(inode.blocks, held * BS / 512, "i_blocks");
    let (extents, nodes) =
        crate::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), BS as u32).unwrap();
    for pair in extents.windows(2) {
        let end = pair[0].logical_block + u32::from(pair[0].length);
        assert!(end <= pair[1].logical_block, "extents in order: {pair:?}");
    }
    let mut out = vec![0; len as usize];
    fs.read_ino(ino, 0, &mut out).unwrap();
    (out, extents.len(), nodes.len())
}

#[test]
fn a_zero_range_joins_the_pieces_that_touch() {
    for make in [volume as fn() -> Arc<Image>, journaled] {
        let dev = make();
        let fs = mount(&dev);
        // Written blocks, then the same blocks as holes.
        for (name, written) in [("/data", 1u8), ("/holes", 0)] {
            let ino = fs.apply_create(name, 0o644).unwrap();
            if written == 1 {
                fs.apply_pwrite(name, 0, &[1; 100 * BS as usize]).unwrap();
            }
            for block in 0..60 {
                fs.apply_fallocate_zero_range(ino, block * BS, BS).unwrap();
            }
            let (_, extents, nodes) = contents(&fs, ino, 0);
            assert_eq!(nodes, 0, "{name}: {extents} extents");
            assert!(extents <= 2, "{name}: {extents} extents");
            fs.apply_pwrite(name, 0, &[2; 4 * BS as usize]).unwrap();
            let (out, ..) = contents(&fs, ino, 60 * BS);
            assert!(out[..4 * BS as usize].iter().all(|b| *b == 2), "{name}");
            assert!(out[4 * BS as usize..].iter().all(|b| *b == 0), "{name}");
        }
    }
}

#[test]
fn a_zeroed_part_of_a_fragmented_file_can_be_written() {
    for journal in [false, true] {
        // As many pieces as fit the inode, a leaf, and more than one leaf.
        for pieces in [1u64, 3, 4, 6, 40, 339, 340, 700] {
            let mut dev = formatted(32 << 20, 32 << 20);
            if journal {
                dev = with_journal(dev);
            }
            let fs = mount(&dev);
            let ino = fs.apply_create("/f", 0o644).unwrap();
            let piece = if pieces < 10 { 20 } else { 3 };
            for at in 0..pieces {
                let data = vec![1; (piece * BS) as usize];
                fs.apply_pwrite("/f", at * (piece + 1) * BS, &data).unwrap();
            }
            let len = pieces * (piece + 1) * BS;
            let (mut want, extents, _) = contents(&fs, ino, len);
            assert_eq!(extents as u64, pieces);
            let check = |want: &[u8], what: &str| {
                let (out, ..) = contents(&mount(&dev), ino, want.len() as u64);
                let wrong = want.iter().zip(&out).position(|(a, b)| a != b);
                assert_eq!(wrong, None, "{pieces} pieces: {what}");
            };
            // A block in the middle of a zeroed piece, part of it written.
            for at in [0, pieces / 2, pieces - 1] {
                let from = (at * (piece + 1) * BS) as usize;
                let zeroed = from..from + (piece * BS) as usize;
                fs.apply_fallocate_zero_range(ino, from as u64, piece * BS)
                    .unwrap();
                want[zeroed].fill(0);
                let middle = from + BS as usize + 100;
                fs.apply_pwrite("/f", middle as u64, &[7; 200]).unwrap();
                want[middle..middle + 200].fill(7);
                check(&want, "middle of a zeroed piece");
            }
            // The whole file, holes filled, then written block by block from
            // the last, and once more over all of it.
            fs.apply_fallocate_zero_range(ino, 0, len).unwrap();
            want.fill(0);
            check(&want, "zeroed whole");
            for block in (0..len / BS).rev().step_by(2) {
                let data = vec![(block % 250) as u8 + 1; BS as usize];
                fs.apply_pwrite("/f", block * BS, &data).unwrap();
                want[(block * BS) as usize..][..BS as usize].copy_from_slice(&data);
            }
            check(&want, "every other block written");
            want.fill(9);
            fs.apply_pwrite("/f", 0, &want).unwrap();
            check(&want, "written whole");
            fs.apply_unlink("/f").unwrap();
        }
    }
}

/// A cut without a journal can fall between a bitmap and its checksum. What
/// refuses a change then names the check that puts it right, and no file is
/// harmed.
#[test]
fn a_volume_cut_mid_change_without_a_journal_asks_for_a_check() {
    let dev = volume();
    {
        let fs = mount(&dev);
        fs.apply_create("/a", 0o644).unwrap();
        fs.apply_pwrite("/a", 0, &[1; 9000]).unwrap();
        fs.apply_create("/b", 0o644).unwrap();
        fs.apply_create("/keep", 0o644).unwrap();
        fs.apply_pwrite("/keep", 0, &[5; 9000]).unwrap();
    }
    type Change = fn(&Filesystem) -> Result<()>;
    let changes: [(&str, Change); 4] = [
        ("create", |fs| fs.apply_create("/c", 0o644).map(drop)),
        ("mkdir", |fs| fs.apply_mkdir("/d", 0o755).map(drop)),
        ("write", |fs| fs.apply_pwrite("/b", 0, &[2; 9000]).map(drop)),
        ("unlink", |fs| fs.apply_unlink("/a")),
    ];
    let mut asked = 0;
    for (what, change) in changes {
        cut_after_each_write(
            &dev,
            |cut| change(&Filesystem::mount(cut.clone())?),
            |left, image| {
                let fs = mount(image);
                let answers = [
                    fs.apply_create("/after", 0o644).map(drop),
                    fs.apply_pwrite("/b", 0, &[3; 5000]).map(drop),
                ];
                for answer in answers {
                    if let Err(e) = answer {
                        asked += 1;
                        assert!(
                            matches!(e, Error::NeedsCheck(_))
                                && e.to_string().contains("check the file system"),
                            "{what}, {left} writes: {e:?}"
                        );
                    }
                }
                let mut out = vec![0; 9000];
                let keep = fs.lookup_path_bytes(b"/keep").unwrap();
                fs.read_ino(keep, 0, &mut out).unwrap();
                assert!(out.iter().all(|b| *b == 5), "{what}, {left} writes: /keep");
            },
        );
    }
    assert!(asked > 0, "no cut left a bitmap and its checksum apart");
}

#[test]
fn a_zero_range_longer_than_the_free_space_reads_no_block_bitmap() {
    let dev = formatted(192 << 20, 192 << 20);
    let ino = mount(&dev).apply_create("/f", 0o644).unwrap();
    let reads = Arc::new(Reads(dev.clone(), Mutex::default()));
    let before = dev.bytes();
    let fs = Filesystem::mount(reads.clone()).unwrap();
    let answer = fs.apply_fallocate_zero_range(ino, 0, 1 << 40);
    assert!(matches!(answer, Err(Error::NoSpaceLeftOnDevice)));
    let bitmap = fs.groups[0].block_bitmap * BS;
    assert!(!reads.1.lock().unwrap().contains(&bitmap));
    drop(fs);
    assert!(dev.bytes() == before);
    let fs = mount(&dev);
    // Free space is counted as it is now, not as it was at the mount.
    fs.apply_fallocate_zero_range(ino, 0, 20_000 * BS).unwrap();
    fs.apply_fallocate_punch_hole(ino, 0, 20_000 * BS).unwrap();
    fs.apply_fallocate_zero_range(ino, 0, 40_000 * BS).unwrap();
}

#[test]
fn blocks_of_the_resize_inode_quota_files_and_orphan_file_are_system_blocks() {
    // (inode field in the superblock, feature byte, its bit); the resize
    // inode is inode 7 and has no field.
    for (kind, field, feature, bit) in [
        ("resize inode", 0usize, 0x5C, 0x10u8),
        ("orphan file", 0x280, 0x5D, 0x10),
        ("user quota", 0x240, 0x65, 0x01),
        ("group quota", 0x244, 0x65, 0x01),
        ("project quota", 0x26C, 0x65, 0x01),
    ] {
        let dev = volume();
        let (owner, owned) = {
            let fs = mount(&dev);
            let owner = fs.apply_create("/owner", 0o600).unwrap();
            fs.apply_pwrite("/owner", 0, &[1; BS as usize]).unwrap();
            let (inode, _) = fs.read_inode_verified(owner).unwrap();
            let owned = fs.map_inode_logical(&inode, 0).unwrap().unwrap();
            let mut raw = fs.read_inode_raw(owner).unwrap();
            if field == 0 {
                // Its double-indirect pointer is all the inode maps.
                raw[0x20..0x24].fill(0);
                raw[0x28..0x64].fill(0);
                raw[0x5C..0x60].copy_from_slice(&(owned as u32).to_le_bytes());
                fs.finalize_inode_raw(7, inode.generation, &mut raw)
                    .unwrap();
                fs.write_inode_raw(7, &raw).unwrap();
            }
            (owner, owned)
        };
        file_over(&dev, owned);
        mount(&dev)
            .write_superblock_with(|sb| {
                sb[feature] |= bit;
                if field != 0 {
                    sb[field..field + 4].copy_from_slice(&owner.to_le_bytes());
                }
            })
            .unwrap();
        refused(&dev, kind, |fs| {
            assert!(fs.refuse_system_blocks(owned, 1).is_err(), "{kind}");
            fs.apply_unlink("/f")
        });
    }
}

#[test]
fn a_write_into_the_last_block_an_extent_can_not_end_at_is_refused() {
    let dev = volume();
    mount(&dev).apply_create("/f", 0o644).unwrap();
    let last = u64::from(u32::MAX);
    refused(&dev, "block 2^32 - 1", |fs| {
        let answer = fs.apply_pwrite("/f", last * BS, &[1; 10]);
        assert!(matches!(answer, Err(Error::FileTooLarge)), "{answer:?}");
        answer
    });
    let fs = mount(&dev);
    fs.apply_pwrite("/f", (last - 1) * BS, &[1; 10]).unwrap();
}

#[test]
fn no_room_for_a_tree_block_is_no_space() {
    let dev = volume();
    let ino = {
        let fs = mount(&dev);
        let ino = fs.apply_create("/f", 0o644).unwrap();
        for at in 0..4 {
            fs.apply_pwrite("/f", at * 20 * BS, &[1; 10 * BS as usize])
                .unwrap();
        }
        fs.apply_create("/fill", 0o644).unwrap();
        fill(&fs, "/fill");
        ino
    };
    let no_space = |answer: Result<()>| {
        assert!(
            matches!(answer, Err(Error::NoSpaceLeftOnDevice)),
            "{answer:?}"
        );
        answer
    };
    // Splitting one of the four pieces needs a fifth entry.
    refused(&dev, "zero range", |fs| {
        no_space(fs.apply_fallocate_zero_range(ino, 3 * BS, 3 * BS))
    });
    refused(&dev, "punch", |fs| {
        no_space(fs.apply_fallocate_punch_hole(ino, 3 * BS, 3 * BS))
    });
}

#[test]
fn a_preallocation_too_long_for_one_extent_is_refused_before_any_work() {
    let dev = volume();
    let ino = mount(&dev).apply_create("/f", 0o644).unwrap();
    let before = dev.bytes();
    let reads = Arc::new(Reads(dev.clone(), Mutex::default()));
    let fs = Filesystem::mount(reads.clone()).unwrap();
    reads.1.lock().unwrap().clear();
    let answer = fs.apply_fallocate_keep_size(ino, 0, u64::from(u32::MAX) * BS);
    assert!(
        matches!(answer, Err(Error::InvalidArgument(_))),
        "{answer:?}"
    );
    // The inode and its bitmap; no block bitmap, no search for room.
    let read = reads.1.lock().unwrap().clone();
    assert!(read.len() <= 2, "{} reads: {read:?}", read.len());
    drop(fs);
    assert!(dev.bytes() == before);
}

/// A system block holding a copy of `/f`'s one leaf, its checksum good, and
/// `/f`'s root pointing at the copy. `/f`'s first block is zeroed first.
fn leaf_on_a_system_block(dev: &Arc<Image>) -> (u32, u64) {
    let (ino, node) = deep_file(dev);
    mount(dev).apply_fallocate_zero_range(ino, 0, BS).unwrap();
    let fs = mount(dev);
    let system = match &fs.journal {
        Some(journal) => *journal.lock().unwrap().blocks().last().unwrap(),
        None => {
            let table = u64::from(fs.sb.inodes_per_group) * u64::from(fs.sb.inode_size) / BS;
            fs.groups[0].inode_table + table - 1
        }
    };
    drop(fs);
    let mut leaf = vec![0; BS as usize];
    dev.read_at(node * BS, &mut leaf).unwrap();
    dev.write_at(system * BS, &leaf).unwrap();
    edit_inode(dev, ino, |raw| {
        raw[0x28 + 12 + 4..0x28 + 12 + 8].copy_from_slice(&(system as u32).to_le_bytes());
    });
    let fs = mount(dev);
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let (_, nodes) =
        crate::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), BS as u32).unwrap();
    assert_eq!(nodes, [system]);
    (ino, system)
}

#[test]
fn a_tree_block_on_a_system_block_is_not_written() {
    on_both(|make| {
        let what = |op: &str| format!("{op}, journal {}", mount(&make(16 << 20)).journal.is_some());
        type Op = fn(&Filesystem, u32) -> Result<()>;
        let ops: [(&str, Op); 4] = [
            ("write into a zeroed block", |fs, _| {
                fs.apply_pwrite("/f", 0, &[3; BS as usize]).map(drop)
            }),
            ("punch", |fs, ino| {
                fs.apply_fallocate_punch_hole(ino, 2 * BS, BS)
            }),
            ("truncate", |fs, ino| fs.apply_truncate_shrink(ino, 5 * BS)),
            ("preallocate", |fs, ino| {
                fs.apply_fallocate_keep_size(ino, 40 * BS, BS)
            }),
        ];
        for (op, change) in ops {
            let dev = make(16 << 20);
            let (ino, _) = leaf_on_a_system_block(&dev);
            refused(&dev, &what(op), |fs| change(fs, ino));
        }
        // A truncate a cut left for recovery to finish.
        let dev = make(16 << 20);
        let (ino, system) = leaf_on_a_system_block(&dev);
        edit_inode(&dev, ino, |raw| {
            raw[4..8].copy_from_slice(&(5 * BS as u32).to_le_bytes())
        });
        {
            let fs = mount(&dev);
            let mut buf = BlockBuffer::new(BS as u32);
            fs.buffer_patch_sb_last_orphan(&mut buf, ino).unwrap();
            fs.commit_block_buffer(buf).unwrap();
        }
        let mut before = vec![0; BS as usize];
        dev.read_at(system * BS, &mut before).unwrap();
        let fs = mount(&dev);
        assert_eq!(fs.sb.last_orphan, ino, "{}", what("recovery"));
        let mut after = vec![0; BS as usize];
        dev.read_at(system * BS, &mut after).unwrap();
        assert!(before == after, "{}", what("recovery"));
    });
}

/// An orphan of four blocks, its blocks' bits in the block bitmap set by
/// `bits` and the bitmap's checksum made by `checksum`, as a cut that fell
/// between the two leaves them. With `shared` its xattr block has another
/// user, so recovery keeps that block. Returns the orphan.
fn orphan_cut_mid_commit(
    dev: &Arc<Image>,
    bits_set: bool,
    checksum_set: bool,
    shared: bool,
) -> u32 {
    let (orphan, runs) = {
        let fs = mount(dev);
        let orphan = fs.apply_create("/orphan", 0o644).unwrap();
        fs.apply_pwrite("/orphan", 0, &[2; 4 * BS as usize])
            .unwrap();
        if shared {
            fs.apply_setxattr("/orphan", "user.big", &[1; 2000])
                .unwrap();
        }
        let (inode, _) = fs.read_inode_verified(orphan).unwrap();
        if shared {
            let at = inode.file_acl;
            let mut block = fs.read_block(at).unwrap();
            block[4..8].copy_from_slice(&2u32.to_le_bytes());
            fs.csum.patch_xattr_block(at, &mut block);
            fs.dev.write_at(at * BS, &block).unwrap();
        }
        (orphan, fs.extent_tree_runs(orphan, &inode).unwrap())
    };
    edit_inode(dev, orphan, |raw| raw[0x1A..0x1C].fill(0));
    let fs = mount(dev);
    let set_bits = |fs: &Filesystem, set: bool, restamp: bool| {
        let mut buf = BlockBuffer::new(BS as u32);
        let bitmap = buf.get_mut(fs, fs.groups[0].block_bitmap).unwrap();
        for &(start, len) in &runs {
            for bit in start..start + len {
                let (byte, mask) = ((bit / 8) as usize, 1u8 << (bit % 8));
                bitmap[byte] = if set {
                    bitmap[byte] | mask
                } else {
                    bitmap[byte] & !mask
                };
            }
        }
        if restamp {
            fs.buffer_refresh_bitmap_csum(&mut buf, 0, false).unwrap();
        }
        fs.commit_block_buffer(buf).unwrap();
    };
    set_bits(&fs, checksum_set, true);
    set_bits(&fs, bits_set, false);
    let mut buf = BlockBuffer::new(BS as u32);
    fs.buffer_patch_sb_last_orphan(&mut buf, orphan).unwrap();
    fs.commit_block_buffer(buf).unwrap();
    orphan
}

/// A disk that reorders writes can put the bitmap down before its
/// descriptor; and an xattr block another inode still uses stays allocated.
#[test]
fn a_recovery_cut_either_way_round_is_finished_without_a_journal_only() {
    for (what, bits_set, checksum_set, shared) in [
        ("bits cleared, checksum of them set", false, true, false),
        (
            "bits set, checksum of them cleared, xattr block kept",
            true,
            false,
            true,
        ),
    ] {
        let dev = volume();
        orphan_cut_mid_commit(&dev, bits_set, checksum_set, shared);
        let fs = mount(&dev);
        assert_eq!(fs.sb.last_orphan, 0, "{what}");
        assert!(
            fs.verify_bitmap(&BlockBuffer::new(BS as u32), 0, false)
                .is_ok(),
            "{what}"
        );
        // With a journal no commit is cut in half: the same bitmap is damage.
        let dev = journaled();
        let orphan = orphan_cut_mid_commit(&dev, bits_set, checksum_set, shared);
        assert_eq!(mount(&dev).sb.last_orphan, orphan, "{what}, journal");
    }
}

/// An orphan file mapped by block pointers, its triple-indirect block
/// pointing at itself and its size 8 GiB, is walked no further than the blocks
/// it says it holds: 8 GiB of pointers to itself were each read and listed.
#[test]
fn a_block_mapped_system_file_is_walked_no_further_than_its_blocks() {
    let dev = volume();
    let (file, at) = {
        let fs = mount(&dev);
        let file = fs.apply_create("/o", 0o600).unwrap();
        fs.apply_pwrite("/o", 0, &[1; BS as usize]).unwrap();
        let (inode, _) = fs.read_inode_verified(file).unwrap();
        (file, fs.map_inode_logical(&inode, 0).unwrap().unwrap())
    };
    let pointers: Vec<u8> = (0..BS / 4)
        .flat_map(|_| (at as u32).to_le_bytes())
        .collect();
    dev.write_at(at * BS, &pointers).unwrap();
    edit_inode(&dev, file, |raw| {
        let flags = u32::from_le_bytes(raw[0x20..0x24].try_into().unwrap()) & !0x80000;
        raw[0x20..0x24].copy_from_slice(&flags.to_le_bytes());
        raw[0x28..0x64].fill(0);
        raw[0x28 + 56..0x28 + 60].copy_from_slice(&(at as u32).to_le_bytes());
        raw[0x04..0x08].fill(0);
        raw[0x6C..0x70].copy_from_slice(&2u32.to_le_bytes());
    });
    mount(&dev)
        .write_superblock_with(|sb| {
            sb[0x5D] |= 0x10;
            sb[0x280..0x284].copy_from_slice(&file.to_le_bytes());
        })
        .unwrap();
    let fs = mount(&dev);
    let (hits, misses) = fs.cache.stats();
    let mut runs = Vec::new();
    fs.push_system_file_runs(&mut runs);
    let (h, m) = fs.cache.stats();
    let read = h + m - hits - misses;
    assert!(read < 16, "{read} block reads");
}
