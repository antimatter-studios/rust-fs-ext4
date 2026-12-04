//! Opening a target: an image file or a device, read-only or writable,
//! optionally `--offset` bytes in (a partition inside a whole-disk image).

use std::collections::btree_map::{BTreeMap, Entry};
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex};

use fs_core::cli::CliError;
use fs_ext4::block_io::{BlockDevice, FileDevice};
use fs_ext4::Filesystem;

/// A device that starts `offset` bytes into another.
struct Offset<D> {
    inner: D,
    offset: u64,
    size: u64,
}

impl<D: BlockDevice> Offset<D> {
    fn check(&self, offset: u64, len: usize) -> fs_ext4::Result<u64> {
        let end = offset
            .checked_add(len as u64)
            .ok_or(fs_ext4::Error::OutOfBounds)?;
        if end > self.size {
            return Err(fs_ext4::Error::OutOfBounds);
        }
        Ok(self.offset + offset)
    }
}

impl<D: BlockDevice> BlockDevice for Offset<D> {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_ext4::Result<()> {
        let at = self.check(offset, buf.len())?;
        self.inner.read_at(at, buf)
    }

    fn size_bytes(&self) -> u64 {
        self.size
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> fs_ext4::Result<()> {
        let at = self.check(offset, buf.len())?;
        self.inner.write_at(at, buf)
    }

    fn flush(&self) -> fs_ext4::Result<()> {
        self.inner.flush()
    }

    fn is_writable(&self) -> bool {
        self.inner.is_writable()
    }
}

/// A device whose writes stay in memory, for a trial of a change.
struct Trial {
    inner: Arc<dyn BlockDevice>,
    written: Mutex<BTreeMap<u64, Vec<u8>>>,
}

/// The unit a [`Trial`] keeps what was written in.
const PIECE: u64 = 4096;

impl Trial {
    /// Call `each` for every piece `len` bytes at `offset` touch, with the
    /// piece's number, where in it they start, and where in the `len` bytes.
    fn pieces(
        offset: u64,
        len: usize,
        mut each: impl FnMut(u64, usize, std::ops::Range<usize>) -> fs_ext4::Result<()>,
    ) -> fs_ext4::Result<()> {
        let mut done = 0;
        while done < len {
            let at = offset + done as u64;
            let inside = (at % PIECE) as usize;
            let take = (PIECE as usize - inside).min(len - done);
            each(at / PIECE, inside, done..done + take)?;
            done += take;
        }
        Ok(())
    }

    fn check(&self, offset: u64, len: usize) -> fs_ext4::Result<()> {
        match offset.checked_add(len as u64) {
            Some(end) if end <= self.inner.size_bytes() => Ok(()),
            _ => Err(fs_ext4::Error::OutOfBounds),
        }
    }
}

impl BlockDevice for Trial {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_ext4::Result<()> {
        self.inner.read_at(offset, buf)?;
        let written = self.written.lock().expect("trial device");
        Self::pieces(offset, buf.len(), |piece, inside, part| {
            if let Some(bytes) = written.get(&piece) {
                let len = part.len();
                buf[part].copy_from_slice(&bytes[inside..inside + len]);
            }
            Ok(())
        })
    }

    fn size_bytes(&self) -> u64 {
        self.inner.size_bytes()
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> fs_ext4::Result<()> {
        self.check(offset, buf.len())?;
        let mut written = self.written.lock().expect("trial device");
        Self::pieces(offset, buf.len(), |piece, inside, part| {
            let bytes = match written.entry(piece) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    let mut bytes = vec![0; PIECE as usize];
                    if part.len() < PIECE as usize {
                        let start = piece * PIECE;
                        let held = PIECE.min(self.inner.size_bytes() - start) as usize;
                        self.inner.read_at(start, &mut bytes[..held])?;
                    }
                    e.insert(bytes)
                }
            };
            bytes[inside..inside + part.len()].copy_from_slice(&buf[part]);
            Ok(())
        })
    }

    fn is_writable(&self) -> bool {
        true
    }
}

/// Mount `target` for a trial: what is written stays in memory.
pub fn mount_trial(target: &OsString, offset: u64) -> Result<Filesystem, CliError> {
    Filesystem::mount(Arc::new(Trial {
        inner: open(target, offset, false)?,
        written: Mutex::new(BTreeMap::new()),
    }))
    .map_err(|e| CliError::failed(format!("mount {}: {e}", target.to_string_lossy())))
}

/// Open `target`, `offset` bytes in, read-only or read-write.
pub fn open(
    target: &OsString,
    offset: u64,
    writable: bool,
) -> Result<Arc<dyn BlockDevice>, CliError> {
    let name = target.to_string_lossy();
    let dev = if writable {
        FileDevice::open_path_rw(Path::new(target))
    } else {
        FileDevice::open_path(Path::new(target))
    }
    .map_err(|e| {
        CliError::failed(format!(
            "open {name}{}: {e}",
            if writable { " read-write" } else { "" }
        ))
    })?;
    let size = dev.size_bytes();
    if offset == 0 {
        return Ok(Arc::new(dev));
    }
    if offset >= size {
        return Err(CliError::failed(format!(
            "--offset {offset} is past the end of {name} ({size} bytes)"
        )));
    }
    Ok(Arc::new(Offset {
        inner: dev,
        offset,
        size: size - offset,
    }))
}

/// Open and mount `target`.
pub fn mount(target: &OsString, offset: u64, writable: bool) -> Result<Filesystem, CliError> {
    let dev = open(target, offset, writable)?;
    Filesystem::mount(dev).map_err(|e| {
        CliError::failed(format!(
            "{} is not a readable ext4 filesystem: {e}",
            target.to_string_lossy()
        ))
    })
}
