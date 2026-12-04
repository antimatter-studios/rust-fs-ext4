//! The one block device the integration tests format and mount when they
//! need a volume of their own: an ext4 `BlockDevice` over a
//! [`ScratchImage`], a sparse file in the test scratch directory that is
//! removed when the device is dropped.
//!
//! Disk images belong on disk. Each test file used to define its own
//! device over a `Vec<u8>` the size of the volume and clone it whole for
//! a before/after check, so a test held tens or hundreds of MiB, and
//! libtest multiplied that by every test running at once. Here memory
//! holds only what a test reads, and a snapshot or a comparison is made
//! on disk, 1 MiB at a time.
//!
//! The library's own tests use `src/test_image.rs`, the same adapter for
//! the library's trait as their crate sees it.
#![allow(dead_code)]

use fs_ext4::block_io::BlockDevice;
use fs_ext4::error::{Error, Result};
use fs_ext4_test_support::ScratchImage;
use std::ops::Deref;
use std::sync::Arc;

/// An ext4 block device over an on-disk scratch image, writable unless
/// made by [`ImageDev::read_only`]. Like the in-memory devices it
/// replaces, it refuses I/O past its end and its `flush` has nothing to
/// make durable: the image is scratch.
pub struct ImageDev {
    image: Arc<ScratchImage>,
    writable: bool,
}

impl ImageDev {
    /// A zero-filled volume of `len` bytes, sparse on disk.
    #[track_caller]
    pub fn new(tag: &str, len: u64) -> Arc<Self> {
        Self::over(ScratchImage::new(tag, len))
    }

    /// A device over an existing scratch image.
    pub fn over(image: ScratchImage) -> Arc<Self> {
        Arc::new(Self {
            image: Arc::new(image),
            writable: true,
        })
    }

    /// An independent device over a copy, on disk, of this one as it
    /// stands.
    #[track_caller]
    pub fn snapshot(&self) -> Arc<Self> {
        Self::over(self.image.snapshot())
    }

    /// A read-only device over the same image: reads see every write made
    /// through this one, and its own writes are refused.
    pub fn read_only(&self) -> Arc<Self> {
        Arc::new(Self {
            image: Arc::clone(&self.image),
            writable: false,
        })
    }
}

impl Deref for ImageDev {
    type Target = ScratchImage;

    fn deref(&self) -> &ScratchImage {
        &self.image
    }
}

impl BlockDevice for ImageDev {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.image.len())
        {
            return Err(Error::Corrupt("ImageDev: read past end"));
        }
        Ok(self.image.read_at(offset, buf)?)
    }

    fn size_bytes(&self) -> u64 {
        self.image.len()
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        if !self.writable {
            return Err(Error::Corrupt(
                "block device is read-only (no write_at impl)",
            ));
        }
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.image.len())
        {
            return Err(Error::Corrupt("ImageDev: write past end"));
        }
        Ok(self.image.write_at(offset, buf)?)
    }

    fn flush(&self) -> Result<()> {
        Ok(())
    }

    fn is_writable(&self) -> bool {
        self.writable
    }
}
