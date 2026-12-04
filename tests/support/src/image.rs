//! Disk images for tests live on disk, never in memory.
//!
//! A test volume used to be a `Vec<u8>` the size of the whole image, and
//! a before/after check cloned it again. libtest runs many tests at once,
//! so the suite held several of those copies per thread, hundreds of MiB
//! for data that was mostly zeros. [`ScratchImage`] is the replacement: a
//! sparse file in the test scratch directory ([`crate::temp_dir`]), read
//! and written in place, removed when it is dropped. Memory holds only
//! what a test is looking at: a block, a structure, a 1 MiB chunk of a
//! comparison.
//!
//! The ext4 `BlockDevice` adapters over it are one per crate instance,
//! because the trait is the library's: `tests/image_device/mod.rs` for the
//! integration tests and `src/test_image.rs` for the library's own.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// How much a comparison holds in memory at once, per side.
const CHUNK: usize = 1024 * 1024;

/// The unit in which a write leaves holes alone: smaller than one group's
/// inode table, of which a format fills only the first blocks.
const PIECE: usize = 64 * 1024;

/// The most [`ScratchImage::read`] returns: a region of an image, never a
/// whole one.
pub const MAX_READ: usize = 16 * 1024 * 1024;

static NEXT_IMAGE: AtomicU64 = AtomicU64::new(0);

/// A disk image of fixed length in a sparse scratch file, removed on drop.
///
/// Reads and writes outside `0..len` are refused, as the in-memory
/// volumes it replaces refused them, rather than growing the file.
pub struct ScratchImage {
    path: PathBuf,
    file: File,
    len: u64,
}

impl ScratchImage {
    /// A zero-filled image of `len` bytes. Nothing is allocated until it
    /// is written: the file is sparse.
    #[track_caller]
    pub fn new(tag: &str, len: u64) -> Self {
        let mut image = Self::create(tag);
        image
            .file
            .set_len(len)
            .unwrap_or_else(|error| panic!("size {} to {len}: {error}", image.path.display()));
        image.len = len;
        image
    }

    /// A sparse copy of the image file at `source`, which is left as it
    /// was. Zero chunks of it stay holes in the copy.
    #[track_caller]
    pub fn copy_of(tag: &str, source: impl AsRef<Path>) -> Self {
        let source = source.as_ref();
        let mut copy = Self::create(tag);
        crate::copy_file_sparse(source, &copy.path)
            .unwrap_or_else(|error| panic!("copy {}: {error}", source.display()));
        copy.len = copy.file.metadata().expect("stat scratch image").len();
        copy
    }

    #[track_caller]
    fn create(tag: &str) -> Self {
        let path = PathBuf::from(crate::temp_path!(
            "{tag}-{}-{}.img",
            std::process::id(),
            NEXT_IMAGE.fetch_add(1, Ordering::Relaxed)
        ));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap_or_else(|error| panic!("create {}: {error}", path.display()));
        Self { path, file, len: 0 }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The path as a string, for the APIs and tools that take one. The
    /// scratch directory is inside the repository, so it is UTF-8 there.
    pub fn path_str(&self) -> &str {
        self.path
            .to_str()
            .expect("scratch image paths are built from UTF-8")
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn check(&self, offset: u64, len: usize, what: &str) -> io::Result<()> {
        match offset.checked_add(len as u64) {
            Some(end) if end <= self.len => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "{what} of {len} bytes at {offset} is past the end of a {}-byte image",
                    self.len
                ),
            )),
        }
    }

    /// Fill `buf` from `offset`.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.check(offset, buf.len(), "read")?;
        self.file.read_exact_at(buf, offset)
    }

    /// Write `buf` at `offset`. Zeros over a hole are left as the hole,
    /// which reads the same: a format clears its inode tables and journal,
    /// and those zeros are most of what a test would otherwise write.
    pub fn write_at(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        self.check(offset, buf.len(), "write")?;
        let mut at = offset;
        for piece in buf.chunks(PIECE) {
            let zeros = piece.iter().all(|byte| *byte == 0);
            if !(zeros && self.is_hole(at, piece.len() as u64)) {
                self.file.write_all_at(piece, at)?;
            }
            at += piece.len() as u64;
        }
        Ok(())
    }

    /// Whether nothing was ever written to these bytes of the file.
    #[cfg(target_os = "linux")]
    fn is_hole(&self, offset: u64, len: u64) -> bool {
        use std::os::fd::AsRawFd;

        let Ok(start) = libc::off_t::try_from(offset) else {
            return false;
        };
        // SAFETY: The descriptor stays open for the call. It moves only the
        // file position, which the positioned reads and writes here ignore.
        let data = unsafe { libc::lseek(self.file.as_raw_fd(), start, libc::SEEK_DATA) };
        match u64::try_from(data) {
            Ok(data) => data >= offset + len,
            // ENXIO: no data from here to the end of the file.
            Err(_) => io::Error::last_os_error().raw_os_error() == Some(libc::ENXIO),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn is_hole(&self, _offset: u64, _len: u64) -> bool {
        false
    }

    /// `len` bytes from `offset`: a region, at most [`MAX_READ`].
    #[track_caller]
    pub fn read(&self, offset: u64, len: usize) -> Vec<u8> {
        assert!(
            len <= MAX_READ,
            "read of {len} bytes: a test reads a region of an image, at most {MAX_READ}"
        );
        let mut bytes = vec![0; len];
        self.read_at(offset, &mut bytes)
            .unwrap_or_else(|error| panic!("read {}: {error}", self.path.display()));
        bytes
    }

    /// Write `bytes` at `offset`: planted damage, a patched structure.
    #[track_caller]
    pub fn write(&self, offset: u64, bytes: &[u8]) {
        self.write_at(offset, bytes)
            .unwrap_or_else(|error| panic!("write {}: {error}", self.path.display()));
    }

    /// A sparse copy of the image as it stands. Not a reflink: that would
    /// first force this image's own pages out to the disk, and most scratch
    /// images are gone before anything else would.
    #[track_caller]
    pub fn snapshot(&self) -> Self {
        let copy = Self::new("snapshot", self.len);
        let mut chunk = vec![0; CHUNK];
        let mut offset = 0u64;
        while offset < self.len {
            let count = (self.len - offset).min(CHUNK as u64) as usize;
            self.read_at(offset, &mut chunk[..count])
                .unwrap_or_else(|error| panic!("read {}: {error}", self.path.display()));
            copy.write(offset, &chunk[..count]);
            offset += count as u64;
        }
        copy
    }

    /// Whether every byte of the image is zero, read 1 MiB at a time.
    #[track_caller]
    pub fn all_zero(&self) -> bool {
        let mut chunk = vec![0; CHUNK];
        let mut offset = 0u64;
        while offset < self.len {
            let count = (self.len - offset).min(CHUNK as u64) as usize;
            self.read_at(offset, &mut chunk[..count])
                .unwrap_or_else(|error| panic!("read {}: {error}", self.path.display()));
            if chunk[..count].iter().any(|byte| *byte != 0) {
                return false;
            }
            offset += count as u64;
        }
        true
    }

    /// The first byte offset at which the two images differ, compared
    /// 1 MiB at a time; a difference in length is a difference at the
    /// shorter one's end.
    #[track_caller]
    pub fn first_difference(&self, other: &Self) -> Option<u64> {
        let mut found = None;
        self.compare(other, CHUNK as u64, |offset| {
            found = Some(offset);
            false
        });
        found.or_else(|| (self.len != other.len).then_some(self.len.min(other.len)))
    }

    /// Whether the two images hold the same bytes.
    #[track_caller]
    pub fn same_as(&self, other: &Self) -> bool {
        self.first_difference(other).is_none()
    }

    /// The start offset of every `unit`-sized piece in which the two
    /// images differ. Lengths must match.
    #[track_caller]
    pub fn differences(&self, other: &Self, unit: u64) -> Vec<u64> {
        assert_eq!(self.len, other.len, "compare images of different sizes");
        assert!(unit > 0, "a unit of comparison is at least a byte");
        let mut units = Vec::new();
        self.compare(other, unit, |offset| {
            let start = offset / unit * unit;
            if units.last() != Some(&start) {
                units.push(start);
            }
            true
        });
        units
    }

    /// Calls `differs(offset)` with the first differing byte of each
    /// differing `unit`, in order, until it returns false.
    #[track_caller]
    fn compare(&self, other: &Self, unit: u64, mut differs: impl FnMut(u64) -> bool) {
        let len = self.len.min(other.len);
        let mut left = vec![0; CHUNK];
        let mut right = vec![0; CHUNK];
        let mut offset = 0u64;
        while offset < len {
            let count = (len - offset).min(CHUNK as u64) as usize;
            self.read_at(offset, &mut left[..count])
                .unwrap_or_else(|error| panic!("read {}: {error}", self.path.display()));
            other
                .read_at(offset, &mut right[..count])
                .unwrap_or_else(|error| panic!("read {}: {error}", other.path.display()));
            let mut at = 0;
            while at < count {
                let Some(position) = left[at..count]
                    .iter()
                    .zip(&right[at..count])
                    .position(|(l, r)| l != r)
                else {
                    break;
                };
                let byte = offset + (at + position) as u64;
                if !differs(byte) {
                    return;
                }
                let next_unit = (byte / unit + 1).saturating_mul(unit);
                if next_unit >= offset + count as u64 {
                    break;
                }
                at = (next_unit - offset) as usize;
            }
            offset += count as u64;
        }
    }
}

impl Drop for ScratchImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
