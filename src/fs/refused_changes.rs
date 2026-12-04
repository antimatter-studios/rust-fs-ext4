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
    vec![
        ("superblock", 0),
        ("descriptors", 1),
        ("block bitmap", fs.groups[0].block_bitmap),
        ("inode bitmap", fs.groups[0].inode_bitmap),
        ("inode table", fs.groups[0].inode_table),
    ]
}

#[test]
fn freeing_a_file_over_system_blocks_changes_nothing() {
    let blocks = system_blocks(&volume());
    for (kind, block) in blocks {
        let dev = volume();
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
    let mut blocks = system_blocks(&formatted(16 << 20, 17 << 20));
    blocks.push(("past the volume", (16 << 20) / BS));
    for (kind, block) in blocks {
        let dev = formatted(16 << 20, 17 << 20);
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
    let dev = volume();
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
    let dev = volume();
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

    let dev = volume();
    mount(&dev).apply_create("/f", 0o644).unwrap();
    clear_bitmap(&dev, true, 10, false);
    refused(&dev, "a new file's inode", |fs| {
        fs.apply_create("/h", 0o644)
    });
}

#[test]
fn an_inode_in_use_that_the_bitmap_calls_free_is_not_given_out() {
    let dev = volume();
    mount(&dev).apply_create("/f", 0o644).unwrap();
    clear_bitmap(&dev, true, 10, true);
    refused(&dev, "create", |fs| fs.apply_create("/h", 0o644));
    refused(&dev, "mkdir", |fs| fs.apply_mkdir("/h", 0o755));
    refused(&dev, "symlink", |fs| fs.apply_symlink("t", "/h"));
}

#[test]
fn a_name_for_a_reserved_or_free_inode_changes_nothing() {
    // Inode 8, the journal's, as a regular file with data; then the same
    // file with its inode-bitmap bit clear.
    for (kind, to) in [("reserved", 8u32), ("free", 0)] {
        let dev = volume();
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
    let dev = volume();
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
    // One 2-block file, and every free run one block long.
    let dev = volume();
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
