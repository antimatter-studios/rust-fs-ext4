//! A write cut anywhere inside one commit on a volume without a journal
//! leaves every file readable as it was before or as it is after (#695).
//!
//! Without a journal the commit's blocks go straight to their homes, so
//! the order they go in is the only protection a power cut gets. They used
//! to go in block-number order, so a parent index node or the inode could
//! land before the new tree block it points to. A cut between the two left
//! a pointer to whatever the block held before, the next read failed with
//! `BadChecksum { what: "extent block" }`, and `e2fsck` cleared the node
//! with the data it mapped.
//!
//! The test builds a file on a formatted scratch image (this crate's
//! mkfs writes no journal), records every device write of one more
//! `pwrite` into a hole, and replays each prefix of those writes onto a
//! copy of the volume as it stood before. Every copy must mount, read the
//! file back as its old or its new bytes, and pass the in-tree verifier.

use super::concurrent_writers::formatted;
use super::*;
use crate::features::FsFlavor;
use crate::test_image::ImageDev;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// One device write and its payload, in submission order.
#[derive(Clone)]
struct RecordedWrite {
    offset: u64,
    bytes: Vec<u8>,
}

impl RecordedWrite {
    fn replay(&self, image: &ImageDev) {
        image.write(self.offset, &self.bytes);
    }
}

/// A scratch image that records successful writes while recording is enabled.
struct RecordingDev {
    image: Arc<ImageDev>,
    recording: AtomicBool,
    writes: Mutex<Vec<RecordedWrite>>,
}

impl RecordingDev {
    fn new(image: Arc<ImageDev>) -> Arc<Self> {
        Arc::new(Self {
            image,
            recording: AtomicBool::new(false),
            writes: Mutex::new(Vec::new()),
        })
    }
}

impl BlockDevice for RecordingDev {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.image.as_ref().read_at(offset, buf)
    }

    fn size_bytes(&self) -> u64 {
        self.image.size_bytes()
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        if self.recording.load(Ordering::SeqCst) {
            let mut writes = self.writes.lock().unwrap();
            self.image.as_ref().write_at(offset, buf)?;
            writes.push(RecordedWrite {
                offset,
                bytes: buf.to_vec(),
            });
            Ok(())
        } else {
            self.image.as_ref().write_at(offset, buf)
        }
    }

    fn flush(&self) -> Result<()> {
        self.image.flush()
    }

    fn is_writable(&self) -> bool {
        self.image.is_writable()
    }
}

// A cut between bitmap and descriptor writes can require a check before
// further writes. An allocation probe may be refused for that reason.
fn allocation_after_cut(result: Result<u32>) -> Result<Option<u32>> {
    match result {
        Err(Error::NeedsCheck("a group bitmap does not match its checksum")) => Ok(None),
        other => other.map(Some),
    }
}

/// An independent image for a cut, so writes after remount cannot affect
/// the next prefix.
fn replay_prefix(pristine: &ImageDev, writes: &[RecordedWrite]) -> Arc<ImageDev> {
    let image = pristine.snapshot();
    for write in writes {
        write.replay(&image);
    }
    image
}

const BLOCK: u64 = 4096;

/// The bytes block `i` of the file holds once written.
fn block_bytes(i: u64) -> Vec<u8> {
    vec![(i % 251) as u8 + 1; BLOCK as usize]
}

/// The file's whole contents, read on a fresh mount of `image`, or why
/// they could not be read.
fn read_file(image: &Arc<ImageDev>, ino: u32) -> std::result::Result<Vec<u8>, String> {
    let fs = Filesystem::mount(image.clone()).map_err(|e| format!("mount: {e:?}"))?;
    let (inode, _) = fs
        .read_inode_verified(ino)
        .map_err(|e| format!("inode: {e:?}"))?;
    crate::file_io::read_all(&fs, &inode).map_err(|e| format!("read: {e:?}"))
}

/// What the in-tree verifier finds wrong with `image`.
fn verify_errors(image: &Arc<ImageDev>, files: &[u32]) -> Vec<String> {
    let fs = match Filesystem::mount(image.clone()) {
        Ok(fs) => fs,
        Err(e) => return vec![format!("mount: {e:?}")],
    };
    let mut errors = match crate::verify::verify(&fs) {
        Ok(report) => report.errors,
        Err(e) => return vec![format!("verify: {e:?}")],
    };
    // The verifier claims file data but does not check the allocation
    // bits of the extent nodes themselves.
    for &ino in files {
        if let Ok(nodes) = extent_nodes(&fs, ino) {
            for block in nodes {
                match node_is_allocated(&fs, block) {
                    Ok(true) => {}
                    Ok(false) => errors.push(format!(
                        "inode {ino}: extent node {block} is reachable but free"
                    )),
                    Err(e) => errors.push(format!("extent node {block} allocation: {e:?}")),
                }
            }
        }
    }
    errors
}

fn extent_nodes(fs: &BorrowedFilesystem<'_>, ino: u32) -> Result<Vec<u64>> {
    let (inode, _) = fs.read_inode_verified(ino)?;
    crate::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), fs.sb.block_size())
        .map(|(_, nodes)| nodes)
}

fn node_is_allocated(fs: &BorrowedFilesystem<'_>, block: u64) -> Result<bool> {
    let (group, bit, _) = fs.group_chunks(block, 1)?[0];
    let bitmap = fs.committed_block_bitmap(group)?;
    Ok(bitmap[(bit / 8) as usize] & (1 << (bit % 8)) != 0)
}

/// A formatted volume without a journal on a recording device, mounted.
fn volume() -> (Arc<RecordingDev>, Filesystem) {
    let dev = RecordingDev::new(formatted(FsFlavor::Ext4, true));
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    (dev, fs)
}

/// The extent root's (depth, entries) for `ino`.
fn shape(fs: &BorrowedFilesystem<'_>, ino: u32) -> (u16, u16) {
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let root = crate::extent::ExtentHeader::parse(&inode.block).unwrap();
    (root.depth, root.entries)
}

/// Run `change` on the mounted volume, recording its device writes, and
/// replay each prefix of them onto the volume as it stood before. At every
/// cut each of `files` must read back as its contents before or after the
/// change, and the verifier must find nothing. Returns what went wrong at
/// every cut, and how many writes the change issued.
fn every_cut(
    dev: &Arc<RecordingDev>,
    fs: Filesystem,
    files: &[u32],
    change: impl FnOnce(&BorrowedFilesystem<'_>),
) -> (Vec<String>, usize) {
    let read_all = |image: &Arc<ImageDev>| -> Vec<std::result::Result<Vec<u8>, String>> {
        files.iter().map(|&ino| read_file(image, ino)).collect()
    };
    let pristine = dev.image.snapshot();
    let old: Vec<Vec<u8>> = read_all(&pristine)
        .into_iter()
        .map(|r| r.unwrap())
        .collect();

    dev.recording.store(true, Ordering::SeqCst);
    change(&fs);
    dev.recording.store(false, Ordering::SeqCst);
    drop(fs);
    let new: Vec<Vec<u8>> = read_all(&dev.image)
        .into_iter()
        .map(|r| r.unwrap())
        .collect();
    assert_ne!(old, new, "the change changed nothing");
    let writes = dev.writes.lock().unwrap().clone();
    assert!(
        writes.len() > 1,
        "the change issued {} device writes",
        writes.len()
    );

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let image = replay_prefix(&pristine, &writes[..cut]);
        for (i, read) in read_all(&image).into_iter().enumerate() {
            match read {
                Ok(data) if data == old[i] || data == new[i] => {}
                Ok(_) => wrong.push(format!(
                    "cut after write {cut} of {}: inode {}: neither the old nor the new contents",
                    writes.len(),
                    files[i]
                )),
                Err(e) => wrong.push(format!(
                    "cut after write {cut} of {}: inode {}: {e}",
                    writes.len(),
                    files[i]
                )),
            }
        }
        let errors = verify_errors(&image, files);
        if !errors.is_empty() {
            wrong.push(format!(
                "cut after write {cut} of {}: verify: {errors:?}",
                writes.len()
            ));
        }
    }
    (wrong, writes.len())
}

/// Write one block at each of `before` in turn into a new `/f`, then cut
/// the `pwrite` of one more block at `hole` after each of its writes.
/// Returns what went wrong at every cut, and how many writes it issued.
fn cut_every_write(before: &[u64], hole: u64, depth_after: u16) -> (Vec<String>, usize) {
    let (dev, fs) = volume();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    for &i in before {
        fs.apply_pwrite_ino(ino, i * BLOCK, &block_bytes(i))
            .unwrap();
    }
    every_cut(&dev, fs, &[ino], |fs| {
        fs.apply_pwrite_ino(ino, hole * BLOCK, &block_bytes(hole))
            .unwrap();
        assert_eq!(
            shape(fs, ino).0,
            depth_after,
            "the tree's depth after the write"
        );
    })
}

/// The fifth extent does not fit in the inode: the root moves into a new
/// leaf and the inode becomes an index pointing at it.
#[test]
fn a_cut_inside_a_root_promotion_leaves_the_old_or_the_new_file() {
    let before: Vec<u64> = (0..4).map(|i| i * 2).collect();
    let (wrong, writes) = cut_every_write(&before, 8, 1);
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// `/f` holds `pieces` one-block extents with a hole between each, and
/// `/neighbor` one block. Filling the hole before the last piece grows the
/// tree from `before` to `after` without changing the file's size, and
/// every cut of that write leaves both files whole.
fn extent_growth_survives_write_cuts(pieces: u64, before: (u16, u16), after: (u16, u16)) {
    let (dev, fs) = volume();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let neighbor = fs.apply_create("/neighbor", 0o644).unwrap();
    fs.apply_pwrite_ino(neighbor, 0, &[0x79; BLOCK as usize])
        .unwrap();
    for piece in 0..pieces {
        fs.apply_pwrite_ino(ino, 2 * piece * BLOCK, &[0x47; BLOCK as usize])
            .unwrap();
    }
    assert_eq!(shape(&fs, ino), before, "the tree before the write");
    let offset = (2 * pieces - 3) * BLOCK;
    let (wrong, writes) = every_cut(&dev, fs, &[ino, neighbor], |fs| {
        fs.apply_pwrite_ino(ino, offset, &[0xa5; BLOCK as usize])
            .unwrap();
        assert_eq!(shape(fs, ino), after, "the tree after the write");
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// A 4 KiB node holds (4096 - 12) / 12 = 340 entries.
const NODE_CAPACITY: u64 = (BLOCK - 12) / 12;

#[test]
fn extent_root_promotion_survives_write_cuts() {
    extent_growth_survives_write_cuts(4, (0, 4), (1, 1));
}

#[test]
fn extent_index_root_promotion_survives_write_cuts() {
    // Three half-full leaves and a full fourth leaf fill the inline index.
    extent_growth_survives_write_cuts(NODE_CAPACITY + 3 * (NODE_CAPACITY / 2), (1, 4), (2, 2));
}

/// Punching the middle of the first of four extents needs a fifth entry,
/// so the root moves into a new leaf. That leaf must not land on a block
/// the old inode still maps.
#[test]
fn extent_punch_root_promotion_survives_write_cuts() {
    let (dev, fs) = volume();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    for at in [0, 20, 40, 60] {
        fs.apply_pwrite_ino(ino, at * BLOCK, &vec![0x47; 10 * BLOCK as usize])
            .unwrap();
    }
    let (wrong, writes) = every_cut(&dev, fs, &[ino], |fs| {
        fs.apply_fallocate_punch_hole(ino, 3 * BLOCK, 3 * BLOCK)
            .unwrap();
        assert_eq!(shape(fs, ino), (1, 1), "the tree after the punch");
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// Group `gi`'s descriptor on `dev`, with `set` or-ed into its flags and
/// its checksum recomputed.
fn set_group_flags(dev: &Arc<RecordingDev>, gi: usize, set: u16) {
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let bs = u64::from(fs.sb.block_size());
    let (bgt_block, off) = fs.sb.descriptor_location(gi as u64);
    let ds = fs.sb.desc_size as usize;
    let mut raw = fs.read_block(bgt_block).unwrap();
    let flags = u16::from_le_bytes(raw[off + 0x12..off + 0x14].try_into().unwrap()) | set;
    raw[off + 0x12..off + 0x14].copy_from_slice(&flags.to_le_bytes());
    if let Some(c) =
        crate::checksum::group_desc_csum(&fs.sb, &fs.csum, gi as u32, &raw[off..off + ds])
    {
        raw[off + 0x1e..off + 0x20].copy_from_slice(&c.to_le_bytes());
    }
    drop(fs);
    dev.write_at(bgt_block * bs, &raw).unwrap();
}

/// A 2 KiB-block volume (this crate's mkfs makes more than one group only
/// from 2 KiB up) of three groups whose group 0 is full and whose
/// group 1 is untouched and `BLOCK_UNINIT`, its bitmap block zeroed as a
/// lazy mkfs leaves it, and a one-block `/f` in group 0. Returns the
/// device and `/f`'s inode.
fn volume_before_an_uninit_group() -> (Arc<RecordingDev>, u32) {
    const SIZE: u64 = 80 << 20;
    const BS: u64 = 2048;
    let dev = RecordingDev::new(ImageDev::new("write-order", SIZE));
    crate::mkfs::format_filesystem(dev.as_ref(), None, Some([0x61; 16]), SIZE, BS as u32).unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    assert!(fs.groups.len() >= 2, "{} groups", fs.groups.len());
    let untouched = fs.groups[1].free_blocks_count;
    let ino = fs.apply_create("/f", 0o644).unwrap();
    fs.apply_pwrite_ino(ino, 0, &[0x47; BS as usize]).unwrap();
    let filler = fs.apply_create("/filler", 0o644).unwrap();
    drop(fs);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let room = u64::from(fs.groups[0].free_blocks_count);
    fs.apply_pwrite_ino(filler, 0, &vec![0x33; (room * BS) as usize])
        .unwrap();
    drop(fs);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert_eq!(fs.groups[0].free_blocks_count, 0, "group 0 is full");
    assert_eq!(
        fs.groups[1].free_blocks_count, untouched,
        "group 1 is untouched"
    );
    let bitmap = fs.groups[1].block_bitmap;
    drop(fs);
    dev.write_at(bitmap * BS, &[0; BS as usize]).unwrap();
    set_group_flags(&dev, 1, crate::bgd::BgdFlags::BLOCK_UNINIT.bits());
    (dev, ino)
}

/// A write whose block lands in a group still `BLOCK_UNINIT` on disk. Until
/// the descriptor that clears the flag is on disk, every reader takes the
/// group as empty, so a cut after the inode names the block and before the
/// descriptor left a live block free: the next write took it, and the file
/// read the other file's bytes.
#[test]
fn a_cut_inside_a_write_into_an_uninit_group_leaves_no_live_block_free() {
    let (dev, ino) = volume_before_an_uninit_group();
    let pristine = dev.image.snapshot();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.allocation_groups()[1]
        .flags()
        .contains(crate::bgd::BgdFlags::BLOCK_UNINIT));
    let old = read_file(&pristine, ino).unwrap();
    dev.recording.store(true, Ordering::SeqCst);
    fs.apply_pwrite_ino(ino, 4 * 2048, &[0xa5; 2048]).unwrap();
    dev.recording.store(false, Ordering::SeqCst);
    assert!(
        !fs.allocation_groups()[1]
            .flags()
            .contains(crate::bgd::BgdFlags::BLOCK_UNINIT),
        "the write allocated in group 1"
    );
    drop(fs);
    let new = read_file(&dev.image, ino).unwrap();
    let writes = dev.writes.lock().unwrap().clone();

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        // An unrelated write after the remount must not take a live block.
        let cut_dev = replay_prefix(&pristine, &writes[..cut]);
        {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            let other = fs.apply_create("/other", 0o644).unwrap();
            fs.apply_pwrite_ino(other, 0, &[0x5a; 8 * 2048]).unwrap();
        }
        match read_file(&cut_dev, ino) {
            Ok(data) if data == old || data == new => {}
            Ok(_) => wrong.push(format!(
                "cut after write {cut} of {}: /f is neither old nor new",
                writes.len()
            )),
            Err(e) => wrong.push(format!("cut after write {cut} of {}: {e}", writes.len())),
        }
        let errors = verify_errors(&cut_dev, &[]);
        if !errors.is_empty() {
            wrong.push(format!(
                "cut after write {cut} of {}: verify: {errors:?}",
                writes.len()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} writes:\n{}",
        writes.len(),
        wrong.join("\n")
    );
}

/// A new inode in a group still `INODE_UNINIT` on disk. Until the
/// descriptor that clears the flag is on disk, readers take every inode of
/// the group as unused, so a cut after the directory entry names the inode
/// and before the descriptor leaves the name on an inode the next mkdir
/// hands out again. A new directory is placed away from group 0, so with
/// every other group `INODE_UNINIT` it lands in one of them.
#[test]
fn a_cut_inside_a_mkdir_into_an_uninit_inode_group_leaves_no_live_inode_free() {
    const SIZE: u64 = 80 << 20;
    let dev = RecordingDev::new(ImageDev::new("write-order", SIZE));
    crate::mkfs::format_filesystem(dev.as_ref(), None, Some([0x62; 16]), SIZE, 2048).unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    let per_group = fs.sb.inodes_per_group;
    let groups: Vec<(usize, u64)> = (1..fs.groups.len())
        .map(|gi| (gi, fs.groups[gi].inode_bitmap))
        .collect();
    drop(fs);
    for (gi, bitmap) in groups {
        dev.write_at(bitmap * 2048, &[0; 2048]).unwrap();
        set_group_flags(&dev, gi, crate::bgd::BgdFlags::INODE_UNINIT.bits());
    }

    let pristine = dev.image.snapshot();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    dev.recording.store(true, Ordering::SeqCst);
    let ino = fs.apply_mkdir("/new", 0o755).unwrap();
    dev.recording.store(false, Ordering::SeqCst);
    assert!(ino > per_group, "the mkdir took inode {ino}, in group 0");
    drop(fs);
    let writes = dev.writes.lock().unwrap().clone();

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        // An unrelated mkdir after the remount must not take a live inode:
        // where the cut left `/new` named, `/other` is another inode.
        let cut_dev = replay_prefix(&pristine, &writes[..cut]);
        {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            let other = allocation_after_cut(fs.apply_mkdir("/other", 0o755)).unwrap();
            if let (Some(other), Ok(named)) = (other, fs.resolve(b"/new")) {
                if named == other {
                    wrong.push(format!(
                        "cut after write {cut} of {}: /new and /other are both inode {other}",
                        writes.len()
                    ));
                }
            }
        }
        let errors = verify_errors(&cut_dev, &[]);
        if !errors.is_empty() {
            wrong.push(format!(
                "cut after write {cut} of {}: verify: {errors:?}",
                writes.len()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} writes:\n{}",
        writes.len(),
        wrong.join("\n")
    );
}

/// A fresh 80 MiB volume of 2 KiB blocks as this crate's mkfs formats it:
/// three groups, no flex_bg and no uninit flags, so a new inode outside
/// group 0 lands in a group whose inode bitmap is already initialised.
fn initialised_groups_volume(seed: u8) -> Arc<RecordingDev> {
    const SIZE: u64 = 80 << 20;
    let dev = RecordingDev::new(ImageDev::new("write-order", SIZE));
    crate::mkfs::format_filesystem(dev.as_ref(), None, Some([seed; 16]), SIZE, 2048).unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    assert!(fs.groups.len() >= 3, "{} groups", fs.groups.len());
    for (gi, group) in fs.allocation_groups().iter().enumerate() {
        assert!(
            !group.flags().contains(crate::bgd::BgdFlags::INODE_UNINIT),
            "group {gi} is INODE_UNINIT"
        );
    }
    drop(fs);
    dev
}

/// The names in each of `dirs` that resolve on `fs`, with the inode each
/// names, leaving out `.` and `..`.
fn named_inodes(fs: &BorrowedFilesystem<'_>, dirs: &[&str]) -> Vec<(String, u32)> {
    let mut names = Vec::new();
    for dir in dirs {
        let Ok(ino) = fs.resolve(dir.as_bytes()) else {
            continue;
        };
        for entry in fs.read_dir_ino(ino).unwrap() {
            if entry.name == b"." || entry.name == b".." {
                continue;
            }
            let name = String::from_utf8_lossy(&entry.name);
            names.push((format!("{}/{name}", dir.trim_end_matches('/')), entry.inode));
        }
    }
    names
}

/// Record `change` on `dev`, then replay each prefix of its writes. At
/// every cut each name in `dirs` must point at an inode the bitmap shows as
/// used and the table holds as live; and after a remount and `more`
/// creates, no inode may carry two names.
fn every_cut_names_only_allocated_inodes(
    dev: &Arc<RecordingDev>,
    dirs: &[&str],
    change: impl FnOnce(&BorrowedFilesystem<'_>) -> u32,
    more: impl Fn(&BorrowedFilesystem<'_>),
) -> (Vec<String>, usize) {
    let per_group = {
        let fs = Filesystem::mount(dev.clone()).unwrap();
        fs.sb.inodes_per_group
    };
    let pristine = dev.image.snapshot();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    dev.recording.store(true, Ordering::SeqCst);
    let ino = change(&fs);
    dev.recording.store(false, Ordering::SeqCst);
    assert!(ino > per_group, "the change took inode {ino}, in group 0");
    drop(fs);
    let writes = dev.writes.lock().unwrap().clone();

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let at = format!("cut after write {cut} of {}", writes.len());
        let cut_dev = replay_prefix(&pristine, &writes[..cut]);
        {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            for (name, ino) in named_inodes(&fs, dirs) {
                if !fs.inode_bit_is_set(ino).unwrap() {
                    wrong.push(format!(
                        "{at}: {name} names inode {ino}, free in its bitmap"
                    ));
                }
                match fs.read_inode_verified(ino) {
                    Ok((inode, _))
                        if inode.mode != 0 && inode.links_count > 0 && inode.dtime == 0 => {}
                    Ok((inode, _)) => wrong.push(format!(
                        "{at}: {name} names inode {ino}, not live in the table \
                         (mode {:o}, links {}, dtime {})",
                        inode.mode, inode.links_count, inode.dtime
                    )),
                    Err(e) => wrong.push(format!("{at}: {name} names inode {ino}: {e:?}")),
                }
            }
        }
        // Later creates, across remounts, must never hand out an inode a
        // name already holds.
        for _ in 0..2 {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            more(&fs);
        }
        let fs = Filesystem::mount(cut_dev.clone()).unwrap();
        let mut seen: BTreeMap<u32, String> = BTreeMap::new();
        for (name, ino) in named_inodes(&fs, dirs) {
            if let Some(first) = seen.insert(ino, name.clone()) {
                wrong.push(format!("{at}: {first} and {name} are both inode {ino}"));
            }
        }
        drop(fs);
        let errors = verify_errors(&cut_dev, &[]);
        if !errors.is_empty() {
            wrong.push(format!("{at}: verify: {errors:?}"));
        }
    }
    (wrong, writes.len())
}

/// A new directory in an initialised group (#711). The inode bitmap and
/// the new inode's table block used to go out after the parent's directory
/// block, so a cut between them left `/new` naming an inode the bitmap
/// showed as free, and the next directory created in that group took it.
#[test]
fn a_cut_inside_a_mkdir_into_an_initialised_group_names_only_allocated_inodes() {
    let dev = initialised_groups_volume(0x63);
    let (wrong, writes) = every_cut_names_only_allocated_inodes(
        &dev,
        &["/"],
        |fs| fs.apply_mkdir("/new", 0o755).unwrap(),
        |fs| {
            for i in 0.. {
                let name = format!("/e{i}");
                if fs.resolve(name.as_bytes()).is_err() {
                    for j in i..i + 8 {
                        if allocation_after_cut(fs.apply_mkdir(&format!("/e{j}"), 0o755))
                            .unwrap()
                            .is_none()
                        {
                            break;
                        }
                    }
                    break;
                }
            }
        },
    );
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// A new regular file in an initialised group outside group 0 (#711). A
/// file goes beside its parent, so with group 0's inodes all taken the
/// create in `/` takes an inode in group 1 while the entry goes in the root
/// directory's block in group 0, which block-number order wrote first.
#[test]
fn a_cut_inside_a_create_into_an_initialised_group_names_only_allocated_inodes() {
    let dev = initialised_groups_volume(0x64);
    {
        let fs = Filesystem::mount(dev.clone()).unwrap();
        let fill = fs.groups[0].free_inodes_count;
        let fill_dir = fs.apply_create("/fill-0", 0o644).unwrap();
        assert!(fill_dir <= fs.sb.inodes_per_group, "filling group 0");
        for i in 1..fill {
            fs.apply_create(&format!("/fill-{i}"), 0o644).unwrap();
        }
    }
    {
        let fs = Filesystem::mount(dev.clone()).unwrap();
        assert_eq!(fs.groups[0].free_inodes_count, 0, "group 0 is full");
    }
    let (wrong, writes) = every_cut_names_only_allocated_inodes(
        &dev,
        &["/"],
        |fs| fs.apply_create("/f", 0o644).unwrap(),
        |fs| {
            for i in 0.. {
                let name = format!("/g{i}");
                if fs.resolve(name.as_bytes()).is_err() {
                    for j in i..i + 4 {
                        if allocation_after_cut(fs.apply_create(&format!("/g{j}"), 0o644))
                            .unwrap()
                            .is_none()
                        {
                            break;
                        }
                    }
                    break;
                }
            }
        },
    );
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// What a group's bitmap says, as its descriptor records it: the free
/// count and the bitmap's checksum (zero without metadata_csum).
type BitmapSummary = (u32, u32);

/// Where a descriptor records one of its group's bitmaps.
struct BitmapFields {
    what: &'static str,
    /// The flag that says the bitmap on disk is not to be read.
    uninit: u16,
    free_lo: usize,
    free_hi: usize,
    csum_lo: usize,
    csum_hi: usize,
}

const BLOCK_FIELDS: BitmapFields = BitmapFields {
    what: "block",
    uninit: crate::bgd::BgdFlags::BLOCK_UNINIT.bits(),
    free_lo: crate::bgd::OFF_FREE_BLOCKS_LO,
    free_hi: crate::bgd::OFF_FREE_BLOCKS_HI,
    csum_lo: 0x18,
    csum_hi: 0x38,
};

const INODE_FIELDS: BitmapFields = BitmapFields {
    what: "inode",
    uninit: crate::bgd::BgdFlags::INODE_UNINIT.bits(),
    free_lo: crate::bgd::OFF_FREE_INODES_LO,
    free_hi: crate::bgd::OFF_FREE_INODES_HI,
    csum_lo: 0x1A,
    csum_hi: 0x3A,
};

/// Replay each prefix of `writes` onto `pristine` and, at every cut, hold
/// each group's descriptor against its block and inode bitmaps on disk. A
/// descriptor may lag its bitmap -- the two are separate blocks, and one of
/// them lands first -- but must never describe a bitmap that has not
/// reached the disk: a descriptor that counts freed blocks or inodes before
/// the bitmap that frees them has a free count the bitmap does not hold and
/// a bitmap checksum that does not match, and a kernel mount marks the
/// group corrupt (#712). Its used-directories count is held the same way
/// against the directories the inode bitmap on disk holds: an rmdir must
/// not lower it before the bitmap frees the directory's inode (#719).
fn descriptors_ahead_of_bitmaps(pristine: &Arc<ImageDev>, writes: &[RecordedWrite]) -> Vec<String> {
    let fs = Filesystem::mount(pristine.clone()).unwrap();
    let bs = fs.sb.block_size() as usize;
    let ds = fs.sb.desc_size as usize;
    // Per group, the inode bitmap bits of every inode that is a directory
    // before the change or after it: the directories a bitmap holds are
    // its set bits among these.
    let finished = replay_prefix(pristine, writes);
    let inode_size = fs.sb.inode_size as usize;
    let directories: Vec<Vec<usize>> = fs
        .groups
        .iter()
        .map(|g| {
            (0..fs.sb.inodes_per_group as usize)
                .filter(|bit| {
                    [pristine, &finished].iter().any(|image| {
                        let offset = g.inode_table * bs as u64 + (bit * inode_size) as u64;
                        let mut mode = [0; 2];
                        image.as_ref().read_at(offset, &mut mode).unwrap();
                        u16::from_le_bytes(mode) & 0xF000 == 0x4000
                    })
                })
                .collect()
        })
        .collect();
    let mut seen_dirs: Vec<Vec<u32>> = vec![Vec::new(); fs.groups.len()];
    let csum = fs.csum.enabled.then_some(fs.csum.seed);
    // Per group and bitmap: the descriptor, the bitmap block, its coverage.
    let mut checks: Vec<(usize, &BitmapFields, u64, usize, u64, usize)> = Vec::new();
    for (gi, g) in fs.groups.iter().enumerate() {
        let (desc_block, off) = fs.sb.descriptor_location(gi as u64);
        for (fields, bitmap, per_group) in [
            (&BLOCK_FIELDS, g.block_bitmap, fs.sb.blocks_per_group),
            (&INODE_FIELDS, g.inode_bitmap, fs.sb.inodes_per_group),
        ] {
            let coverage = (per_group as usize).div_ceil(8);
            checks.push((gi, fields, desc_block, off, bitmap, coverage));
        }
    }
    drop(fs);
    let u16_at = |b: &[u8], at: usize| u32::from(u16::from_le_bytes([b[at], b[at + 1]]));
    let wide = ds >= 64;
    // Without a wide descriptor only the checksum's low half is kept.
    let sum_mask = if wide { u32::MAX } else { 0xFFFF };
    let mut seen: Vec<Vec<BitmapSummary>> = vec![Vec::new(); checks.len()];
    let mut wrong = Vec::new();
    let image = pristine.snapshot();
    for cut in 0..=writes.len() {
        if cut > 0 {
            writes[cut - 1].replay(&image);
        }
        for (i, &(gi, fields, desc_block, off, bitmap_block, coverage)) in checks.iter().enumerate()
        {
            let bitmap = image.read(bitmap_block * bs as u64, coverage);
            let free = bitmap.iter().map(|b| b.count_zeros()).sum::<u32>();
            let sum = csum.map_or(0, |s| crate::checksum::linux_crc32c(s, &bitmap) & sum_mask);
            let on_disk = (free, sum);
            if !seen[i].contains(&on_disk) {
                seen[i].push(on_disk);
            }
            let descriptor = image.read(desc_block * bs as u64 + off as u64, ds);
            let d = descriptor.as_slice();
            if u16_at(d, 0x12) & u32::from(fields.uninit) != 0 {
                continue;
            }
            let hi = |at: usize| if wide { u16_at(d, at) << 16 } else { 0 };
            let described = (
                u16_at(d, fields.free_lo) | hi(fields.free_hi),
                csum.map_or(0, |_| u16_at(d, fields.csum_lo) | hi(fields.csum_hi)),
            );
            if std::ptr::eq(fields, &INODE_FIELDS) {
                let dirs = directories[gi]
                    .iter()
                    .filter(|&&bit| bitmap[bit / 8] & (1 << (bit % 8)) != 0)
                    .count() as u32;
                if !seen_dirs[gi].contains(&dirs) {
                    seen_dirs[gi].push(dirs);
                }
                let said =
                    u16_at(d, crate::bgd::OFF_USED_DIRS_LO) | hi(crate::bgd::OFF_USED_DIRS_HI);
                if !seen_dirs[gi].contains(&said) {
                    wrong.push(format!(
                        "cut after write {cut} of {}: group {gi}'s descriptor says {said} \
                         directories used, the inode bitmap on disk holds {dirs}",
                        writes.len(),
                    ));
                }
            }
            if !seen[i].contains(&described) {
                wrong.push(format!(
                    "cut after write {cut} of {}: group {gi}'s descriptor says {} {what}s \
                     free (bitmap checksum {:#x}), the {what} bitmap on disk {} ({:#x})",
                    writes.len(),
                    described.0,
                    described.1,
                    on_disk.0,
                    on_disk.1,
                    what = fields.what,
                ));
            }
        }
    }
    wrong
}

/// Run `change` on `fs`, recording its writes, and return what
/// [`descriptors_ahead_of_bitmaps`] finds at every cut, and the writes.
fn descriptor_cuts(
    dev: &Arc<RecordingDev>,
    fs: Filesystem,
    change: impl FnOnce(&BorrowedFilesystem<'_>),
) -> (Vec<String>, usize) {
    let pristine = dev.image.snapshot();
    dev.recording.store(true, Ordering::SeqCst);
    change(&fs);
    dev.recording.store(false, Ordering::SeqCst);
    drop(fs);
    let writes = dev.writes.lock().unwrap().clone();
    (
        descriptors_ahead_of_bitmaps(&pristine, &writes),
        writes.len(),
    )
}

/// A punch that frees blocks and allocates a new leaf: the descriptor that
/// credits the freed blocks must not reach the disk before the bitmap that
/// frees them.
#[test]
fn a_cut_inside_a_punch_never_leaves_a_descriptor_ahead_of_its_bitmap() {
    let (dev, fs) = volume();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    for at in [0, 20, 40, 60] {
        fs.apply_pwrite_ino(ino, at * BLOCK, &vec![0x47; 10 * BLOCK as usize])
            .unwrap();
    }
    let (wrong, writes) = descriptor_cuts(&dev, fs, |fs| {
        fs.apply_fallocate_punch_hole(ino, 3 * BLOCK, 3 * BLOCK)
            .unwrap();
        assert_eq!(shape(fs, ino), (1, 1), "the tree after the punch");
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// A punch that frees blocks in full group 0 and takes its new leaf from
/// group 1, still `BLOCK_UNINIT` on disk. The descriptor block that clears
/// group 1's flag goes out early, and it also holds group 0's descriptor,
/// which must not yet count the blocks the punch frees.
#[test]
fn a_cut_inside_a_punch_that_clears_block_uninit_never_leaves_a_descriptor_ahead() {
    const SIZE: u64 = 80 << 20;
    const BS: u64 = 2048;
    let dev = RecordingDev::new(ImageDev::new("write-order", SIZE));
    crate::mkfs::format_filesystem(dev.as_ref(), None, Some([0x63; 16]), SIZE, BS as u32).unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    assert!(fs.groups.len() >= 2, "{} groups", fs.groups.len());
    let ino = fs.apply_create("/f", 0o644).unwrap();
    for at in [0, 20, 40, 60] {
        fs.apply_pwrite_ino(ino, at * BS, &vec![0x47; 10 * BS as usize])
            .unwrap();
    }
    let filler = fs.apply_create("/filler", 0o644).unwrap();
    drop(fs);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let room = u64::from(fs.groups[0].free_blocks_count);
    fs.apply_pwrite_ino(filler, 0, &vec![0x33; (room * BS) as usize])
        .unwrap();
    drop(fs);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert_eq!(fs.groups[0].free_blocks_count, 0, "group 0 is full");
    let bitmap = fs.groups[1].block_bitmap;
    let same_block = fs.sb.descriptor_location(0).0 == fs.sb.descriptor_location(1).0;
    assert!(same_block, "groups 0 and 1 share a descriptor block");
    drop(fs);
    dev.write_at(bitmap * BS, &[0; BS as usize]).unwrap();
    set_group_flags(&dev, 1, crate::bgd::BgdFlags::BLOCK_UNINIT.bits());

    let fs = Filesystem::mount(dev.clone()).unwrap();
    let (wrong, writes) = descriptor_cuts(&dev, fs, |fs| {
        fs.apply_fallocate_punch_hole(ino, 3 * BS, 3 * BS).unwrap();
        assert_eq!(shape(fs, ino), (1, 1), "the tree after the punch");
        assert!(
            !fs.allocation_groups()[1]
                .flags()
                .contains(crate::bgd::BgdFlags::BLOCK_UNINIT),
            "the punch took its leaf from group 1"
        );
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// A create and then an unlink in a group whose inode bitmap is already
/// initialised: at no cut may the descriptor's free inode count or inode
/// bitmap checksum describe an inode bitmap that is not on disk. The
/// unlink's freed inode was credited before the bitmap freed it.
#[test]
fn a_cut_inside_a_create_or_an_unlink_never_leaves_a_descriptor_ahead_of_its_inode_bitmap() {
    let dev = initialised_groups_volume(0x64);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let (wrong, writes) = descriptor_cuts(&dev, fs, |fs| {
        fs.apply_create("/new", 0o644).unwrap();
    });
    assert!(
        wrong.is_empty(),
        "create, {writes} writes:\n{}",
        wrong.join("\n")
    );

    dev.writes.lock().unwrap().clear();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let (wrong, writes) = descriptor_cuts(&dev, fs, |fs| {
        fs.apply_unlink("/new").unwrap();
    });
    assert!(
        wrong.is_empty(),
        "unlink, {writes} writes:\n{}",
        wrong.join("\n")
    );
}

/// An 80 MiB ext4 volume without a journal, of `block_size` blocks, with
/// or without metadata_csum, holding `/d/a` and `/d/b`, two files of a
/// block each, and an empty directory `/d/s`.
fn volume_with_names(block_size: u32, csum: bool, seed: u8) -> Arc<RecordingDev> {
    const SIZE: u64 = 80 << 20;
    let dev = RecordingDev::new(ImageDev::new("write-order", SIZE));
    crate::mkfs::format_filesystem(dev.as_ref(), None, Some([seed; 16]), SIZE, block_size).unwrap();
    if !csum {
        // The checksums mkfs wrote stay where they are, unread.
        let mut sb = Superblock::read(dev.as_ref()).unwrap().raw;
        let ro = u32::from_le_bytes(sb[0x64..0x68].try_into().unwrap());
        let ro = ro & !features::RoCompat::METADATA_CSUM.bits();
        sb[0x64..0x68].copy_from_slice(&ro.to_le_bytes());
        dev.write_at(crate::superblock::SUPERBLOCK_OFFSET, &sb)
            .unwrap();
    }
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    assert_eq!(fs.csum.enabled, csum, "metadata_csum");
    fs.apply_mkdir("/d", 0o755).unwrap();
    for (name, byte) in [("/d/a", 0x41), ("/d/b", 0x42)] {
        let ino = fs.apply_create(name, 0o644).unwrap();
        fs.apply_pwrite_ino(ino, 0, &vec![byte; block_size as usize])
            .unwrap();
    }
    fs.apply_mkdir("/d/s", 0o755).unwrap();
    drop(fs);
    dev
}

/// Record `change` on `dev`, which frees an inode, then replay each prefix
/// of its writes. At every cut each name under `/` and `/d` must point at
/// an inode the table holds as live; and after remounts and more creates in
/// `/d`, no inode may carry two names (#717).
fn every_cut_names_only_live_inodes(
    dev: &Arc<RecordingDev>,
    change: impl FnOnce(&BorrowedFilesystem<'_>),
) -> (Vec<String>, usize) {
    const DIRS: [&str; 3] = ["/", "/d", "/d/s"];
    let pristine = dev.image.snapshot();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    dev.recording.store(true, Ordering::SeqCst);
    change(&fs);
    dev.recording.store(false, Ordering::SeqCst);
    drop(fs);
    let writes = dev.writes.lock().unwrap().clone();
    dev.writes.lock().unwrap().clear();

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let at = format!("cut after write {cut} of {}", writes.len());
        let cut_dev = RecordingDev::new(replay_prefix(&pristine, &writes[..cut]));
        {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            for dir in DIRS {
                if let Ok(ino) = fs.resolve(dir.as_bytes()) {
                    if let Err(e) = fs.read_dir_ino(ino) {
                        wrong.push(format!("{at}: {dir} names inode {ino}, unreadable: {e:?}"));
                    }
                }
            }
            if !wrong.is_empty() && wrong.last().unwrap().starts_with(&at) {
                continue;
            }
            for (name, ino) in named_inodes(&fs, &DIRS) {
                match fs.read_inode_verified(ino) {
                    Ok((inode, _))
                        if inode.mode != 0 && inode.links_count > 0 && inode.dtime == 0 => {}
                    Ok((inode, _)) => wrong.push(format!(
                        "{at}: {name} names inode {ino}, cleared in the table \
                         (mode {:o}, links {}, dtime {})",
                        inode.mode, inode.links_count, inode.dtime
                    )),
                    Err(e) => wrong.push(format!("{at}: {name} names inode {ino}: {e:?}")),
                }
            }
        }
        // Later creates beside the names, across remounts, must never hand
        // out an inode a name already holds.
        for round in 0..2 {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            for i in 0..4 {
                let name = format!("/d/n{round}-{i}");
                if let Err(e) = allocation_after_cut(fs.apply_create(&name, 0o644)) {
                    wrong.push(format!("{at}: create {name}: {e:?}"));
                }
            }
        }
        let fs = Filesystem::mount(cut_dev.clone()).unwrap();
        let mut seen: BTreeMap<u32, String> = BTreeMap::new();
        for (name, ino) in named_inodes(&fs, &DIRS) {
            if let Some(first) = seen.insert(ino, name.clone()) {
                wrong.push(format!("{at}: {first} and {name} are both inode {ino}"));
            }
        }
    }
    (wrong, writes.len())
}

/// Each of unlink, rmdir and rename-over, cut after every write, on each
/// kind of volume. Returns what went wrong, labelled.
fn freed_inode_cuts(block_size: u32, csum: bool) -> Vec<String> {
    type Change = fn(&BorrowedFilesystem<'_>);
    let changes: [(&str, Change); 3] = [
        ("unlink /d/a", |fs| fs.apply_unlink("/d/a").unwrap()),
        ("rmdir /d/s", |fs| fs.apply_rmdir("/d/s").unwrap()),
        ("rename /d/b over /d/a", |fs| {
            fs.apply_rename("/d/b", "/d/a", true).unwrap()
        }),
    ];
    let mut wrong = Vec::new();
    for (i, (what, change)) in changes.into_iter().enumerate() {
        let dev = volume_with_names(block_size, csum, 0x70 + i as u8);
        let (found, writes) = every_cut_names_only_live_inodes(&dev, change);
        let kind = if csum {
            "metadata_csum"
        } else {
            "no metadata_csum"
        };
        wrong.extend(
            found
                .into_iter()
                .map(|w| format!("{what}, {block_size}-byte blocks, {kind}, {writes} writes: {w}")),
        );
    }
    wrong
}

/// Unlink, rmdir and rename-over free an inode. Its cleared table slot used
/// to go out with the directory block that drops its name, in block order,
/// so a cut between them left the name on a cleared inode (#717).
#[test]
fn a_cut_inside_an_unlink_rmdir_or_rename_over_never_names_a_cleared_inode_2k_csum() {
    let wrong = freed_inode_cuts(2048, true);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_cut_inside_an_unlink_rmdir_or_rename_over_never_names_a_cleared_inode_2k_no_csum() {
    let wrong = freed_inode_cuts(2048, false);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_cut_inside_an_unlink_rmdir_or_rename_over_never_names_a_cleared_inode_4k_csum() {
    let wrong = freed_inode_cuts(4096, true);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_cut_inside_an_unlink_rmdir_or_rename_over_never_names_a_cleared_inode_4k_no_csum() {
    let wrong = freed_inode_cuts(4096, false);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The removed directory's inode shares its table block with `/d`'s, whose
/// link count the rmdir lowers. That block goes out twice: first with only
/// `/d`'s slot changed, before the directory block, then as staged, after.
#[test]
fn an_rmdir_writes_a_table_block_holding_a_freed_and_a_changed_inode_twice() {
    let dev = volume_with_names(2048, true, 0x7a);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let dir = fs.resolve(b"/d").unwrap();
    let ino = fs.resolve(b"/d/s").unwrap();
    let (table, _) = bgd::locate_inode(&fs.sb, &fs.groups, ino).unwrap();
    let (dir_table, _) = bgd::locate_inode(&fs.sb, &fs.groups, dir).unwrap();
    assert_eq!(table, dir_table, "/d and /d/s share a table block");
    let bs = u64::from(fs.sb.block_size());
    let (dir_inode, _) = fs.read_inode_verified(dir).unwrap();
    let dir_block = crate::extent::map_logical(&dir_inode.block, fs.dev.as_ref(), bs as u32, 0)
        .unwrap()
        .unwrap();
    dev.recording.store(true, Ordering::SeqCst);
    fs.apply_rmdir("/d/s").unwrap();
    dev.recording.store(false, Ordering::SeqCst);
    let writes = dev.writes.lock().unwrap().clone();
    let at = |block: u64| -> Vec<usize> {
        (0..writes.len())
            .filter(|&i| writes[i].offset == block * bs)
            .collect()
    };
    let (tables, dirs) = (at(table), at(dir_block));
    assert_eq!(tables.len(), 2, "table block writes at {tables:?}");
    assert_eq!(dirs.len(), 1, "directory block writes at {dirs:?}");
    assert!(
        tables[0] < dirs[0] && dirs[0] < tables[1],
        "table block at {tables:?}, directory block at {dirs:?}"
    );
}

/// An rmdir in a group whose inode bitmap is already initialised: at no
/// cut may the descriptor's used-directories count leave out a directory
/// the inode bitmap on disk still holds (#719).
#[test]
fn a_cut_inside_an_rmdir_never_leaves_a_descriptor_ahead_of_its_inode_bitmap() {
    let dev = initialised_groups_volume(0x65);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let (wrong, writes) = descriptor_cuts(&dev, fs, |fs| {
        fs.apply_mkdir("/d", 0o755).unwrap();
    });
    assert!(
        wrong.is_empty(),
        "mkdir, {writes} writes:\n{}",
        wrong.join("\n")
    );

    dev.writes.lock().unwrap().clear();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let (wrong, writes) = descriptor_cuts(&dev, fs, |fs| {
        fs.apply_rmdir("/d").unwrap();
    });
    assert!(
        wrong.is_empty(),
        "rmdir, {writes} writes:\n{}",
        wrong.join("\n")
    );
}

/// A full leaf takes one more extent and splits in place (#704).
#[test]
fn extent_leaf_split_survives_write_cuts() {
    extent_growth_survives_write_cuts(NODE_CAPACITY, (1, 1), (1, 2));
}

/// A full leaf takes one more extent: it splits into a new leaf the index
/// in the inode must point at.
#[test]
fn a_cut_inside_a_leaf_split_leaves_the_old_or_the_new_file() {
    // A 4 KiB leaf holds (4096 - 12) / 12 = 340 extents.
    let before: Vec<u64> = (0..340).map(|i| i * 2).collect();
    let (wrong, writes) = cut_every_write(&before, 1, 1);
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}

/// The rightmost leaf and the index above it are both full. Cutting the
/// next split must leave the entire old path or the entire new one visible.
#[test]
fn a_cut_inside_an_index_split_leaves_the_old_or_the_new_file() {
    // At 1 KiB a node holds 84 entries. Appending splits each full leaf
    // into 42 and 43. The root promoted at five leaves, leaving two
    // under its left index. Fill the other index and its rightmost leaf.
    const SMALL_BLOCK: u64 = 1024;
    let size: u64 = 8 * 1024 * 1024;
    let dev = RecordingDev::new(ImageDev::new("index-split", size));
    crate::mkfs::format_filesystem_with_flavor(
        dev.as_ref(),
        None,
        Some([0x60; 16]),
        size,
        SMALL_BLOCK as u32,
        FsFlavor::Ext4,
    )
    .unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let pieces = (2 + 83) * 42 + 84;
    for piece in 0..pieces {
        fs.apply_pwrite_ino(ino, 2 * piece * SMALL_BLOCK, &[0x47; SMALL_BLOCK as usize])
            .unwrap();
    }
    assert_eq!(shape(&fs, ino), (2, 2), "the tree before the write");
    let before = fs.read_inode_verified(ino).unwrap().0.blocks;
    let old_nodes = extent_nodes(&fs, ino).unwrap();
    let free_before = Superblock::read(dev.as_ref()).unwrap().free_blocks_count;
    let (wrong, writes) = every_cut(&dev, fs, &[ino], |fs| {
        let offset = (2 * pieces - 3) * SMALL_BLOCK;
        fs.apply_pwrite_ino(ino, offset, &[0xa5; SMALL_BLOCK as usize])
            .unwrap();
        assert_eq!(shape(fs, ino), (2, 3), "the tree after the write");
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));

    let fs = Filesystem::mount(dev.clone()).unwrap();
    let after = fs.read_inode_verified(ino).unwrap().0.blocks;
    assert_eq!(after - before, 3 * (SMALL_BLOCK / 512));
    let new_nodes = extent_nodes(&fs, ino).unwrap();
    let retired: Vec<_> = old_nodes
        .iter()
        .filter(|node| !new_nodes.contains(node))
        .collect();
    assert_eq!(retired.len(), 2);
    for &block in retired {
        assert!(!node_is_allocated(&fs, block).unwrap());
    }
    let free_after = Superblock::read(dev.as_ref()).unwrap().free_blocks_count;
    assert_eq!(free_before - free_after, 3);
}

/// A no-journal volume holding `/neighbor`, one block, and `/f`, 400
/// extents of `len` blocks each, `len + 1` blocks apart, in two leaves
/// under the inode. Returns the device, the mount, `/f` and `/neighbor`.
fn two_leaf_file(len: u64) -> (Arc<RecordingDev>, Filesystem, u32, u32) {
    let (dev, fs) = volume();
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let neighbor = fs.apply_create("/neighbor", 0o644).unwrap();
    fs.apply_pwrite_ino(neighbor, 0, &[0x79; BLOCK as usize])
        .unwrap();
    for piece in 0..400 {
        let data: Vec<u8> = (0..len)
            .flat_map(|i| block_bytes(piece * (len + 1) + i))
            .collect();
        fs.apply_pwrite_ino(ino, piece * (len + 1) * BLOCK, &data)
            .unwrap();
    }
    assert_eq!(shape(&fs, ino), (1, 2), "the tree before the punch");
    (dev, fs, ino, neighbor)
}

/// `/f` holds 400 extents of `len` blocks each, `len + 1` blocks apart,
/// so its tree is two leaves under the inode, and `/neighbor` one block.
/// Every cut of `punch(first * BLOCK, count * BLOCK)` leaves both files as
/// they were or as they are after it, and once it is done the tree is
/// `after`, every node of the old tree it no longer uses is free, and
/// `i_blocks` counts the new tree's nodes and the surviving data (#710).
fn punch_across_two_leaves_survives_write_cuts(
    len: u64,
    first: u64,
    count: u64,
    after: (u16, u16),
) {
    let (dev, fs, ino, neighbor) = two_leaf_file(len);
    let old_nodes = extent_nodes(&fs, ino).unwrap();
    let (wrong, writes) = every_cut(&dev, fs, &[ino, neighbor], |fs| {
        fs.apply_fallocate_punch_hole(ino, first * BLOCK, count * BLOCK)
            .unwrap();
        assert_eq!(shape(fs, ino), after, "the tree after the punch");
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));

    let fs = Filesystem::mount(dev.clone()).unwrap();
    let new_nodes = extent_nodes(&fs, ino).unwrap();
    for block in old_nodes.iter().filter(|b| !new_nodes.contains(b)) {
        assert!(
            !node_is_allocated(&fs, *block).unwrap(),
            "old node {block} is still allocated"
        );
    }
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let (extents, _) =
        crate::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), fs.sb.block_size())
            .unwrap();
    let data: u64 = extents.iter().map(|e| e.length as u64).sum();
    assert_eq!(
        inode.blocks,
        (data + new_nodes.len() as u64) * (BLOCK / 512),
        "i_blocks after the punch"
    );
    assert!(verify_errors(&dev.image, &[ino]).is_empty());
}

/// Punching the first extent repacks both leaves (#710).
#[test]
fn a_cut_inside_a_punch_across_two_leaves_leaves_the_old_or_the_new_file() {
    punch_across_two_leaves_survives_write_cuts(1, 0, 1, (1, 2));
}

/// Punching the middle of one extent leaves a head and a tail in its place.
#[test]
fn a_cut_inside_a_punch_that_splits_an_extent_leaves_the_old_or_the_new_file() {
    // Extent 10 covers blocks 40..43; punch its middle block.
    punch_across_two_leaves_survives_write_cuts(3, 41, 1, (1, 2));
}

/// Punching every extent of the second leaf leaves one leaf.
#[test]
fn a_cut_inside_a_punch_that_empties_a_leaf_leaves_the_old_or_the_new_file() {
    // The full leaf split in half at the 341st extent, so the survivors
    // are the first leaf's 170 extents, blocks 0..340.
    punch_across_two_leaves_survives_write_cuts(1, 340, 460, (1, 1));
}

/// Punching the tail of the file but not all of the second leaf copies
/// that leaf alone: the tree keeps both (#718).
#[test]
fn a_cut_inside_a_punch_that_trims_a_leaf_leaves_the_old_or_the_new_file() {
    // The survivors are the first 300 extents, blocks 0..600.
    punch_across_two_leaves_survives_write_cuts(1, 600, 200, (1, 2));
}

/// Without a journal the new tree needs new blocks. On a volume that has
/// none, the punch fails as a full volume does, with ENOSPC, not as a
/// corrupt one, and writes nothing.
#[test]
fn a_punch_on_a_full_volume_fails_with_no_space_and_writes_nothing() {
    let (dev, fs, ino, _) = two_leaf_file(1);
    let filler = fs.apply_create("/filler", 0o644).unwrap();
    let mut at = 0;
    loop {
        match fs.apply_pwrite_ino(filler, at * BLOCK, &[0x33; BLOCK as usize]) {
            Ok(_) => at += 1,
            Err(Error::NoSpaceLeftOnDevice) => break,
            Err(e) => panic!("filling the volume: {e:?}"),
        }
    }
    drop(fs);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(
        Superblock::read(dev.as_ref()).unwrap().free_blocks_count <= 1,
        "the volume is full"
    );
    // The mount's first write clears `EXT4_VALID_FS` in the superblock;
    // let a chmod make it, so what is recorded is the punch alone.
    fs.apply_chmod_ino(ino, 0o600).unwrap();
    let before = dev.image.snapshot();
    dev.recording.store(true, Ordering::SeqCst);
    let result = fs.apply_fallocate_punch_hole(ino, 0, BLOCK);
    dev.recording.store(false, Ordering::SeqCst);
    assert!(
        matches!(result, Err(Error::NoSpaceLeftOnDevice)),
        "the punch on a full volume: {result:?}"
    );
    let w: Vec<(u64, usize)> = dev
        .writes
        .lock()
        .unwrap()
        .iter()
        .map(|w| (w.offset / BLOCK, w.bytes.len()))
        .collect();
    assert!(w.is_empty(), "the punch wrote blocks {w:?}");
    assert!(dev.image.same_as(&before));
}

/// A punch past the end of the file covers no extent: the tree keeps its
/// nodes, nothing is allocated, and no tree block is written.
#[test]
fn a_punch_that_covers_no_extent_leaves_the_tree_where_it_is() {
    let (dev, fs, ino, _) = two_leaf_file(1);
    let nodes = extent_nodes(&fs, ino).unwrap();
    let free = Superblock::read(dev.as_ref()).unwrap().free_blocks_count;
    let blocks = fs.read_inode_verified(ino).unwrap().0.blocks;
    dev.recording.store(true, Ordering::SeqCst);
    fs.apply_fallocate_punch_hole(ino, 10_000 * BLOCK, 100 * BLOCK)
        .unwrap();
    dev.recording.store(false, Ordering::SeqCst);
    assert_eq!(extent_nodes(&fs, ino).unwrap(), nodes, "the tree's nodes");
    assert_eq!(fs.read_inode_verified(ino).unwrap().0.blocks, blocks);
    drop(fs);
    assert_eq!(
        Superblock::read(dev.as_ref()).unwrap().free_blocks_count,
        free,
        "free blocks"
    );
    let writes = dev.writes.lock().unwrap().clone();
    for RecordedWrite { offset, bytes } in &writes {
        let (first, last) = (offset / BLOCK, (offset + bytes.len() as u64 - 1) / BLOCK);
        assert!(
            !nodes.iter().any(|n| (first..=last).contains(n)),
            "a write at {offset} touched a tree node"
        );
        assert!(
            crate::extent::ExtentHeader::parse(bytes).is_err(),
            "a write at {offset} is an extent node"
        );
    }
}

/// A depth-2 tree on 1 KiB blocks, some 88 nodes, repacked by a punch of
/// its first extent: every cut leaves the old file or the new one.
#[test]
fn a_cut_inside_a_punch_of_a_depth_two_tree_leaves_the_old_or_the_new_file() {
    const SMALL_BLOCK: u64 = 1024;
    let size: u64 = 8 * 1024 * 1024;
    let dev = RecordingDev::new(ImageDev::new("punch-depth-two", size));
    crate::mkfs::format_filesystem_with_flavor(
        dev.as_ref(),
        None,
        Some([0x63; 16]),
        size,
        SMALL_BLOCK as u32,
        FsFlavor::Ext4,
    )
    .unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    let ino = fs.apply_create("/f", 0o644).unwrap();
    // As in the index split above: two leaves under the left index, 83
    // under the right, and a full rightmost leaf.
    let pieces = (2 + 83) * 42 + 84;
    for piece in 0..pieces {
        let byte = (piece % 251) as u8 + 1;
        fs.apply_pwrite_ino(ino, 2 * piece * SMALL_BLOCK, &[byte; SMALL_BLOCK as usize])
            .unwrap();
    }
    assert_eq!(shape(&fs, ino), (2, 2), "the tree before the punch");
    let old_nodes = extent_nodes(&fs, ino).unwrap();
    let (wrong, writes) = every_cut(&dev, fs, &[ino], |fs| {
        fs.apply_fallocate_punch_hole(ino, 0, SMALL_BLOCK).unwrap();
        assert_eq!(shape(fs, ino).0, 2, "the tree's depth after the punch");
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let new_nodes = extent_nodes(&fs, ino).unwrap();
    for block in old_nodes.iter().filter(|b| !new_nodes.contains(b)) {
        assert!(!node_is_allocated(&fs, *block).unwrap(), "old node {block}");
    }
}

/// A depth-2 tree on 1 KiB blocks, about 88 nodes: two leaves under the
/// left index, 83 under the right, and a full rightmost leaf. Each extent
/// is one block, one block apart, so a punch of the first block removes
/// one entry of one leaf.
fn depth_two_file(tag: &str) -> (Arc<RecordingDev>, Filesystem, u32) {
    const SMALL_BLOCK: u64 = 1024;
    let size: u64 = 8 * 1024 * 1024;
    let dev = RecordingDev::new(ImageDev::new(tag, size));
    crate::mkfs::format_filesystem_with_flavor(
        dev.as_ref(),
        None,
        Some([0x64; 16]),
        size,
        SMALL_BLOCK as u32,
        FsFlavor::Ext4,
    )
    .unwrap();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let pieces = (2 + 83) * 42 + 84;
    for piece in 0..pieces {
        let byte = (piece % 251) as u8 + 1;
        fs.apply_pwrite_ino(ino, 2 * piece * SMALL_BLOCK, &[byte; SMALL_BLOCK as usize])
            .unwrap();
    }
    assert_eq!(shape(&fs, ino), (2, 2), "the tree before the punch");
    (dev, fs, ino)
}

/// A one-block punch changes one leaf, so it copies only that leaf and
/// the index above it: on a volume with as many free blocks as the tree is
/// deep it succeeds, and the rest of the tree keeps its blocks (#718).
#[test]
fn a_punch_on_a_volume_with_depth_free_blocks_copies_only_the_changed_path() {
    const SMALL_BLOCK: u64 = 1024;
    let (dev, fs, ino) = depth_two_file("punch-changed-path");
    let depth = shape(&fs, ino).0 as u64;
    // Fill the volume one block at a time until only `depth` are free.
    let filler = fs.apply_create("/filler", 0o644).unwrap();
    let free = |dev: &Arc<RecordingDev>| Superblock::read(dev.as_ref()).unwrap().free_blocks_count;
    let mut at = 0;
    while free(&dev) > depth {
        fs.apply_pwrite_ino(filler, at * SMALL_BLOCK, &[0x33; SMALL_BLOCK as usize])
            .unwrap();
        at += 1;
    }
    assert_eq!(free(&dev), depth, "free blocks before the punch");
    let old_nodes = extent_nodes(&fs, ino).unwrap();
    let old_data = crate::file_io::read_all(&fs, &fs.read_inode_verified(ino).unwrap().0).unwrap();

    fs.apply_fallocate_punch_hole(ino, 0, SMALL_BLOCK).unwrap();

    let new_nodes = extent_nodes(&fs, ino).unwrap();
    let copied: Vec<_> = new_nodes
        .iter()
        .filter(|n| !old_nodes.contains(n))
        .collect();
    assert_eq!(copied.len() as u64, depth, "new nodes {copied:?}");
    assert_eq!(new_nodes.len(), old_nodes.len(), "the tree keeps its shape");
    let mut expected = old_data;
    expected[..SMALL_BLOCK as usize].fill(0);
    let data = crate::file_io::read_all(&fs, &fs.read_inode_verified(ino).unwrap().0).unwrap();
    assert!(data == expected, "the file after the punch");
    drop(fs);
    // The punched block and the two retired nodes are free again.
    assert_eq!(free(&dev), 1 + depth, "free blocks after the punch");
    assert!(verify_errors(&dev.image, &[ino]).is_empty());
}

/// Every cut of a one-block punch in a depth-2 tree leaves the old file or
/// the new one, with only the changed path copied (#718).
#[test]
fn a_cut_inside_a_changed_path_punch_leaves_the_old_or_the_new_file() {
    const SMALL_BLOCK: u64 = 1024;
    let (dev, fs, ino) = depth_two_file("punch-changed-path-cuts");
    // The last extent sits in the rightmost leaf, under the right index.
    let last = 2 * ((2 + 83) * 42 + 84 - 1);
    let old_nodes = extent_nodes(&fs, ino).unwrap();
    let (wrong, writes) = every_cut(&dev, fs, &[ino], |fs| {
        fs.apply_fallocate_punch_hole(ino, last * SMALL_BLOCK, SMALL_BLOCK)
            .unwrap();
    });
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
    let fs = Filesystem::mount(dev.clone()).unwrap();
    let new_nodes = extent_nodes(&fs, ino).unwrap();
    let copied = new_nodes.iter().filter(|n| !old_nodes.contains(n)).count();
    assert_eq!(copied, 2, "only the leaf and its index are copied");
    for block in old_nodes.iter().filter(|b| !new_nodes.contains(b)) {
        assert!(!node_is_allocated(&fs, *block).unwrap(), "old node {block}");
    }
}
