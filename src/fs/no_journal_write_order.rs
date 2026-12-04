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
//! The test builds a file on a formatted in-memory volume (this crate's
//! mkfs writes no journal), records every device write of one more
//! `pwrite` into a hole, and replays each prefix of those writes onto a
//! copy of the volume as it stood before. Every copy must mount, read the
//! file back as its old or its new bytes, and pass the in-tree verifier.

use super::concurrent_writers::formatted;
use super::*;
use crate::features::FsFlavor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A device in memory that records, while `recording` is set, every write
/// it is asked for, in order.
struct RecordingDev {
    bytes: Mutex<Vec<u8>>,
    recording: AtomicBool,
    writes: Mutex<Vec<(u64, Vec<u8>)>>,
}

impl RecordingDev {
    fn new(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            bytes: Mutex::new(bytes),
            recording: AtomicBool::new(false),
            writes: Mutex::new(Vec::new()),
        })
    }
}

impl BlockDevice for RecordingDev {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let b = self.bytes.lock().unwrap();
        let start = offset as usize;
        let end = start + buf.len();
        if end > b.len() {
            return Err(Error::Corrupt("RecordingDev: read past end"));
        }
        buf.copy_from_slice(&b[start..end]);
        Ok(())
    }
    fn size_bytes(&self) -> u64 {
        self.bytes.lock().unwrap().len() as u64
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        if self.recording.load(Ordering::SeqCst) {
            self.writes.lock().unwrap().push((offset, buf.to_vec()));
        }
        let mut b = self.bytes.lock().unwrap();
        let start = offset as usize;
        let end = start + buf.len();
        if end > b.len() {
            return Err(Error::Corrupt("RecordingDev: write past end"));
        }
        b[start..end].copy_from_slice(buf);
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        Ok(())
    }
    fn is_writable(&self) -> bool {
        true
    }
}

const BLOCK: u64 = 4096;

/// The bytes block `i` of the file holds once written.
fn block_bytes(i: u64) -> Vec<u8> {
    vec![(i % 251) as u8 + 1; BLOCK as usize]
}

/// The file's whole contents, read on a fresh mount of `image`, or why
/// they could not be read.
fn read_file(image: Vec<u8>, ino: u32) -> std::result::Result<Vec<u8>, String> {
    let fs = Filesystem::mount(RecordingDev::new(image)).map_err(|e| format!("mount: {e:?}"))?;
    let (inode, _) = fs
        .read_inode_verified(ino)
        .map_err(|e| format!("inode: {e:?}"))?;
    crate::file_io::read_all(&fs, &inode).map_err(|e| format!("read: {e:?}"))
}

/// What the in-tree verifier finds wrong with `image`.
fn verify_errors(image: Vec<u8>) -> Vec<String> {
    let fs = match Filesystem::mount(RecordingDev::new(image)) {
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
    let dev = formatted(FsFlavor::Ext4, true);
    let mut image = vec![0; dev.size_bytes() as usize];
    dev.read_at(0, &mut image).unwrap();
    let dev = RecordingDev::new(image);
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
    let image = || dev.bytes.lock().unwrap().clone();
    let read_all = |image: &Vec<u8>| -> Vec<std::result::Result<Vec<u8>, String>> {
        files
            .iter()
            .map(|&ino| read_file(image.clone(), ino))
            .collect()
    };
    let pristine = image();
    let old: Vec<Vec<u8>> = read_all(&pristine)
        .into_iter()
        .map(|r| r.unwrap())
        .collect();

    dev.recording.store(true, Ordering::SeqCst);
    change(&fs);
    dev.recording.store(false, Ordering::SeqCst);
    drop(fs);
    let new: Vec<Vec<u8>> = read_all(&image()).into_iter().map(|r| r.unwrap()).collect();
    assert_ne!(old, new, "the change changed nothing");
    let writes = dev.writes.lock().unwrap().clone();
    assert!(
        writes.len() > 1,
        "the change issued {} device writes",
        writes.len()
    );

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let mut image = pristine.clone();
        for (offset, bytes) in &writes[..cut] {
            let start = *offset as usize;
            image[start..start + bytes.len()].copy_from_slice(bytes);
        }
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
        let errors = verify_errors(image);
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
    let dev = RecordingDev::new(vec![0; SIZE as usize]);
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
    let pristine = dev.bytes.lock().unwrap().clone();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.allocation_groups()[1]
        .flags()
        .contains(crate::bgd::BgdFlags::BLOCK_UNINIT));
    let old = read_file(pristine.clone(), ino).unwrap();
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
    let new = read_file(dev.bytes.lock().unwrap().clone(), ino).unwrap();
    let writes = dev.writes.lock().unwrap().clone();

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let mut image = pristine.clone();
        for (offset, bytes) in &writes[..cut] {
            let start = *offset as usize;
            image[start..start + bytes.len()].copy_from_slice(bytes);
        }
        // An unrelated write after the remount must not take a live block.
        let cut_dev = RecordingDev::new(image);
        {
            let fs = Filesystem::mount(cut_dev.clone()).unwrap();
            let other = fs.apply_create("/other", 0o644).unwrap();
            fs.apply_pwrite_ino(other, 0, &[0x5a; 8 * 2048]).unwrap();
        }
        let image = cut_dev.bytes.lock().unwrap().clone();
        match read_file(image.clone(), ino) {
            Ok(data) if data == old || data == new => {}
            Ok(_) => wrong.push(format!(
                "cut after write {cut} of {}: /f is neither old nor new",
                writes.len()
            )),
            Err(e) => wrong.push(format!("cut after write {cut} of {}: {e}", writes.len())),
        }
        let errors = verify_errors(image);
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
    let dev = RecordingDev::new(vec![0; SIZE as usize]);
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

    let pristine = dev.bytes.lock().unwrap().clone();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    dev.recording.store(true, Ordering::SeqCst);
    let ino = fs.apply_mkdir("/new", 0o755).unwrap();
    dev.recording.store(false, Ordering::SeqCst);
    assert!(ino > per_group, "the mkdir took inode {ino}, in group 0");
    drop(fs);
    let writes = dev.writes.lock().unwrap().clone();

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let mut image = pristine.clone();
        for (offset, bytes) in &writes[..cut] {
            let start = *offset as usize;
            image[start..start + bytes.len()].copy_from_slice(bytes);
        }
        // An unrelated mkdir after the remount must not take a live inode:
        // where the cut left `/new` named, `/other` is another inode.
        let cut_dev = RecordingDev::new(image);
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
        let errors = verify_errors(cut_dev.bytes.lock().unwrap().clone());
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
