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
fn verify_errors(image: &Arc<ImageDev>) -> Vec<String> {
    let fs = match Filesystem::mount(image.clone()) {
        Ok(fs) => fs,
        Err(e) => return vec![format!("mount: {e:?}")],
    };
    match crate::verify::verify(&fs) {
        Ok(report) => report.errors,
        Err(e) => vec![format!("verify: {e:?}")],
    }
}

/// A formatted volume without a journal on a recording device, mounted.
fn volume() -> (Arc<RecordingDev>, Filesystem) {
    let dev = RecordingDev::new(formatted(FsFlavor::Ext4, true));
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    (dev, fs)
}

/// The extent root's (depth, entries) for `ino`.
fn shape(fs: &Filesystem, ino: u32) -> (u16, u16) {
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
    change: impl FnOnce(&Filesystem),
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
        let errors = verify_errors(&image);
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

#[test]
fn extent_root_promotion_survives_write_cuts() {
    extent_growth_survives_write_cuts(4, (0, 4), (1, 1));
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
        let errors = verify_errors(&cut_dev);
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
            let other = fs.apply_mkdir("/other", 0o755).unwrap();
            if let Ok(named) = fs.resolve(b"/new") {
                if named == other {
                    wrong.push(format!(
                        "cut after write {cut} of {}: /new and /other are both inode {other}",
                        writes.len()
                    ));
                }
            }
        }
        let errors = verify_errors(&cut_dev);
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
fn named_inodes(fs: &Filesystem, dirs: &[&str]) -> Vec<(String, u32)> {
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
    change: impl FnOnce(&Filesystem) -> u32,
    more: impl Fn(&Filesystem),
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
        let errors = verify_errors(&cut_dev);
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
                        fs.apply_mkdir(&format!("/e{j}"), 0o755).unwrap();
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
                        fs.apply_create(&format!("/g{j}"), 0o644).unwrap();
                    }
                    break;
                }
            }
        },
    );
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
}
