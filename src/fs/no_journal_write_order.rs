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
//! Each test builds a file on a formatted in-memory volume (this crate's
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

/// Write one block at each of `before` in turn into a new `/f`, then cut
/// the `pwrite` of one more block at `hole` after each of its writes.
/// Returns what went wrong at every cut, and how many writes it issued.
fn cut_every_write(before: &[u64], hole: u64, depth_after: u16) -> (Vec<String>, usize) {
    let dev = formatted(FsFlavor::Ext4, true);
    let mut image = vec![0; dev.size_bytes() as usize];
    dev.read_at(0, &mut image).unwrap();
    let dev = RecordingDev::new(image);
    let fs = Filesystem::mount(dev.clone()).unwrap();
    assert!(fs.journal.is_none(), "the volume has no journal");
    let ino = fs.apply_create("/f", 0o644).unwrap();
    for &i in before {
        fs.apply_pwrite_ino(ino, i * BLOCK, &block_bytes(i))
            .unwrap();
    }
    let depth = |fs: &Filesystem| {
        let (_, raw) = fs.read_inode_verified(ino).unwrap();
        u16::from_le_bytes([raw[0x28 + 6], raw[0x28 + 7]])
    };
    let old = read_file(dev.bytes.lock().unwrap().clone(), ino).unwrap();
    let pristine = dev.bytes.lock().unwrap().clone();

    dev.recording.store(true, Ordering::SeqCst);
    fs.apply_pwrite_ino(ino, hole * BLOCK, &block_bytes(hole))
        .unwrap();
    dev.recording.store(false, Ordering::SeqCst);
    assert_eq!(depth(&fs), depth_after, "the tree's depth after the write");
    drop(fs);
    let new = read_file(dev.bytes.lock().unwrap().clone(), ino).unwrap();
    assert_ne!(old, new);
    let writes = dev.writes.lock().unwrap().clone();
    assert!(
        writes.len() > 1,
        "the write issued {} device writes",
        writes.len()
    );

    let mut wrong = Vec::new();
    for cut in 0..=writes.len() {
        let mut image = pristine.clone();
        for (offset, bytes) in &writes[..cut] {
            let start = *offset as usize;
            image[start..start + bytes.len()].copy_from_slice(bytes);
        }
        match read_file(image.clone(), ino) {
            Ok(data) if data == old || data == new => {}
            Ok(_) => wrong.push(format!(
                "cut after write {cut} of {}: neither the old nor the new contents",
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
    (wrong, writes.len())
}

/// The fifth extent does not fit in the inode: the root moves into a new
/// leaf and the inode becomes an index pointing at it.
#[test]
fn a_cut_inside_a_root_promotion_leaves_the_old_or_the_new_file() {
    let before: Vec<u64> = (0..4).map(|i| i * 2).collect();
    let (wrong, writes) = cut_every_write(&before, 8, 1);
    assert!(wrong.is_empty(), "{writes} writes:\n{}", wrong.join("\n"));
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
