//! `FileAPI::read_dir` skips stale directory entries (#797).
//!
//! A directory entry naming a stale inode (unallocated, reserved or
//! out-of-range, zero mode or link count, bad generation) used to make the
//! whole `FileAPI::read_dir` call fail. The readable entries in the same
//! directory must still list, on both the owned and borrowed ext4 layers.

use fs_core::layers::{FileAPI, OpenVolume};
use fs_core::BlockRead;
use fs_ext4::features::FsFlavor;
use fs_ext4::layers::{BorrowedExt4Volume, Ext4Volume};
use fs_ext4::mkfs::format_filesystem_with_flavor;
use fs_ext4::Filesystem;
use fs_ext4_test_support::ScratchImage;

use crate::image_device::ImageDev;

const SIZE: u64 = 4 << 20;
const BLOCK_SIZE: u32 = 4096;
const STALE_NAMES: [&[u8]; 3] = [b"stale-range", b"stale-reserved", b"stale-freed"];
const LIVE_NAME: &[u8] = b"live";

/// `(physical block, offset in block)` of the dirent `name` in `dir_ino`.
fn find_dirent(fs: &Filesystem, dir_ino: u32, name: &[u8]) -> (u64, usize) {
    let (inode, _) = fs.read_inode_verified(dir_ino).expect("read dir inode");
    let bs = fs.sb.block_size();
    let mut buf = vec![0u8; bs as usize];
    for logical in 0..inode.size.div_ceil(bs as u64) {
        let Some(phys) =
            fs_ext4::extent::map_logical(&inode.block, fs.dev.as_ref(), bs, logical).expect("map")
        else {
            continue;
        };
        fs.dev.read_at(phys * bs as u64, &mut buf).expect("read");
        let mut off = 0usize;
        while off + 8 <= buf.len() {
            let ino = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap());
            let rec_len = u16::from_le_bytes(buf[off + 4..off + 6].try_into().unwrap()) as usize;
            if rec_len < 8 || off + rec_len > buf.len() {
                break;
            }
            let name_len = buf[off + 6] as usize;
            if ino != 0 && 8 + name_len <= rec_len && &buf[off + 8..off + 8 + name_len] == name {
                return (phys, off);
            }
            off += rec_len;
        }
    }
    panic!("dirent {name:?} not found in dir {dir_ino}");
}

/// Point the dirent `name` at `new_ino`, re-sealing its directory block
/// when checksums are enabled.
fn set_dirent_inode(fs: &Filesystem, dir_ino: u32, name: &[u8], new_ino: u32) {
    let (phys, off) = find_dirent(fs, dir_ino, name);
    let bs = fs.sb.block_size() as usize;
    let mut block = fs.read_block(phys).expect("read dir block");
    block[off..off + 4].copy_from_slice(&new_ino.to_le_bytes());
    if fs.csum.enabled && fs_ext4::dir::has_csum_tail(&block) {
        let (inode, _) = fs.read_inode_verified(dir_ino).expect("read dir inode");
        let mut c = fs_ext4::checksum::linux_crc32c(fs.csum.seed, &dir_ino.to_le_bytes());
        c = fs_ext4::checksum::linux_crc32c(c, &inode.generation.to_le_bytes());
        c = fs_ext4::checksum::linux_crc32c(c, &block[..bs - 12]);
        block[bs - 4..].copy_from_slice(&c.to_le_bytes());
    }
    fs.dev
        .write_at(phys * bs as u64, &block)
        .expect("write dir block");
}

fn fixture() -> (std::sync::Arc<ImageDev>, u32, Vec<u8>) {
    let image = ImageDev::new("layers-stale-dir", SIZE);
    format_filesystem_with_flavor(
        &*image,
        Some("stale"),
        Some([9; 16]),
        SIZE,
        BLOCK_SIZE,
        FsFlavor::Ext4,
    )
    .unwrap();
    let dir;
    {
        let fs = Filesystem::mount(image.clone()).unwrap();
        dir = fs.apply_mkdir("/dir", 0o755).unwrap();
        fs.apply_create("/dir/live", 0o644).unwrap();
        for name in STALE_NAMES {
            let path = format!("/dir/{}", String::from_utf8_lossy(name));
            fs.apply_create(&path, 0o644).unwrap();
        }
        let doomed = fs.apply_create("/dir/doomed", 0o644).unwrap();
        fs.apply_unlink("/dir/doomed").unwrap();
        set_dirent_inode(&fs, dir, b"stale-freed", doomed);
        set_dirent_inode(&fs, dir, b"stale-range", fs.sb.inodes_count + 1);
        set_dirent_inode(&fs, dir, b"stale-reserved", 1);
    }
    let bytes = image.read(0, SIZE as usize);
    (image, dir, bytes)
}

/// Read-only `BlockRead` over an `ImageDev`, for the owned volume layer.
struct Source(std::sync::Arc<ImageDev>);

impl BlockRead for Source {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_core::Result<()> {
        let size = self.0.len();
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > size)
        {
            return Err(fs_core::Error::OutOfBounds {
                offset,
                len: buf.len() as u64,
                size,
            });
        }
        ScratchImage::read_at(&self.0, offset, buf).map_err(fs_core::Error::Io)
    }

    fn size_bytes(&self) -> u64 {
        self.0.len()
    }
}

fn names<T: FileAPI<Node = u32>>(volume: &T, dir: &u32) -> Vec<Vec<u8>> {
    let mut names: Vec<Vec<u8>> = volume
        .read_dir(dir)
        .expect("read_dir must not fail on stale entries")
        .into_iter()
        .map(|entry| entry.bytes)
        .collect();
    names.sort();
    names
}

#[test]
fn read_dir_skips_stale_entries_and_lists_the_readable_ones() {
    let (image, dir, bytes) = fixture();
    let owned = Ext4Volume::open(Source(image)).expect("open the volume");
    let borrowed = BorrowedExt4Volume::open_slice(&bytes).expect("open the slice");
    let expected = vec![LIVE_NAME.to_vec()];
    assert_eq!(names(&owned, &dir), expected);
    assert_eq!(names(&borrowed, &dir), expected);
}
