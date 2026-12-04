//! A device over a sparse scratch image on disk that records how far
//! anything has been written into it, so a volume of many block groups
//! costs what its metadata costs, on disk and not in memory. Shared by the
//! mkfs tests that format multi-group volumes.
#![allow(dead_code)]

use fs_ext4::block_io::BlockDevice;
use fs_ext4::error::Result;
use fs_ext4_test_support::ScratchImage;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const CHUNK: u64 = 4096;

/// A device of `size` bytes in a sparse file: only the chunks written to
/// it take space, so a volume of several groups costs what its metadata
/// costs.
pub struct Sparse {
    image: ScratchImage,
    /// One past the last `CHUNK` any write has touched.
    written_end: AtomicU64,
}

impl Sparse {
    pub fn new(size: u64) -> Arc<Self> {
        Arc::new(Self {
            image: ScratchImage::new("sparse-device", size),
            written_end: AtomicU64::new(0),
        })
    }

    /// One past the last byte anything has been written to, rounded up to
    /// a whole 4 KiB chunk.
    pub fn written_end(&self) -> u64 {
        self.written_end.load(Ordering::SeqCst)
    }
}

impl BlockDevice for Sparse {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        assert!(
            offset + buf.len() as u64 <= self.image.len(),
            "read past the end"
        );
        Ok(self.image.read_at(offset, buf)?)
    }
    fn size_bytes(&self) -> u64 {
        self.image.len()
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> Result<()> {
        assert!(
            offset + buf.len() as u64 <= self.image.len(),
            "write past the end"
        );
        if !buf.is_empty() {
            let last_chunk = (offset + buf.len() as u64 - 1) / CHUNK;
            self.written_end
                .fetch_max((last_chunk + 1) * CHUNK, Ordering::SeqCst);
        }
        Ok(self.image.write_at(offset, buf)?)
    }
    fn flush(&self) -> Result<()> {
        Ok(())
    }
    fn is_writable(&self) -> bool {
        true
    }
}
