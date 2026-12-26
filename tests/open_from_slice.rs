//! An image opened over a borrowed `&[u8]`, with no copy (#796).
//!
//! `Filesystem::mount` and `Ext4Volume::open` take a device that is
//! `'static`, so an image already in memory had to be copied before it
//! could be opened. `SliceDevice<'a>` is the device over a slice,
//! `BorrowedFilesystem::open_slice`/`mount_slice` borrow it, and
//! `BorrowedExt4Volume` opens the three layers over the same slice. The
//! lifetime in the types keeps a filesystem from outliving the bytes.

use fs_core::layers::{FileAPI, OpenVolume};
use fs_core::BlockRead;
use fs_ext4::block_io::BlockDevice;
use fs_ext4::features::FsFlavor;
use fs_ext4::layers::BorrowedExt4Volume;
use fs_ext4::mkfs::format_filesystem_with_flavor;
use fs_ext4::{BorrowedFilesystem, Filesystem, SliceDevice};

use crate::image_device::ImageDev;

const SIZE: u64 = 4 << 20;
const BLOCK_SIZE: u32 = 4096;
const HELLO: &[u8] = b"hello from a slice\n";
const SUB: &[u8] = b"inner";

/// A small ext4 volume on a scratch image, its bytes read back into memory
/// once so the borrowed entry points have a slice to read.
fn fixture() -> (std::sync::Arc<ImageDev>, Vec<u8>) {
    let image = ImageDev::new("open-from-slice", SIZE);
    format_filesystem_with_flavor(
        &*image,
        Some("slice"),
        Some([7; 16]),
        SIZE,
        BLOCK_SIZE,
        FsFlavor::Ext4,
    )
    .unwrap();
    {
        let fs = Filesystem::mount(image.clone()).unwrap();
        fs.apply_create("/hello.txt", 0o644).unwrap();
        fs.apply_pwrite("/hello.txt", 0, HELLO).unwrap();
        fs.apply_mkdir("/sub", 0o755).unwrap();
        fs.apply_create("/sub/inner", 0o644).unwrap();
        fs.apply_pwrite("/sub/inner", 0, SUB).unwrap();
    }
    let bytes = image.read(0, SIZE as usize);
    (image, bytes)
}

fn read_path(fs: &BorrowedFilesystem<'_>, path: &[u8]) -> Vec<u8> {
    let ino = fs.lookup_path_bytes(path).expect("lookup");
    let inode = fs.stat_ino(ino).expect("stat");
    let mut buf = vec![0u8; inode.size as usize];
    let read = fs.read_ino(ino, 0, &mut buf).expect("read");
    buf.truncate(read);
    buf
}

#[test]
fn an_image_opened_from_a_slice_reads_the_same_as_one_opened_from_a_device() {
    let (image, bytes) = fixture();
    let borrowed = BorrowedFilesystem::open_slice(&bytes).expect("open from the slice");
    let borrowed_mount = BorrowedFilesystem::mount_slice(&bytes).expect("mount the slice");
    let owned = Filesystem::mount(image.read_only()).expect("mount the device");

    for fs in [&borrowed, &borrowed_mount] {
        assert_eq!(read_path(fs, b"/hello.txt"), HELLO);
        assert_eq!(read_path(fs, b"/sub/inner"), SUB);
    }
    assert_eq!(
        read_path(&borrowed, b"/hello.txt"),
        read_path(&owned, b"/hello.txt")
    );
}

#[test]
fn a_borrowed_slice_device_implements_both_block_traits() {
    let bytes = [1u8, 2, 3, 4];
    let device = SliceDevice::new(&bytes);
    assert_eq!(BlockDevice::size_bytes(&device), 4);
    assert_eq!(BlockRead::size_bytes(&device), 4);
    let mut buf = [0u8; 2];
    BlockDevice::read_at(&device, 2, &mut buf).unwrap();
    assert_eq!(buf, [3, 4]);
    BlockRead::read_at(&device, 0, &mut buf).unwrap();
    assert_eq!(buf, [1, 2]);
    assert!(BlockRead::read_at(&device, 3, &mut buf).is_err());
    assert!(BlockDevice::read_at(&device, u64::MAX, &mut buf).is_err());
}

#[test]
fn a_borrowed_layer_volume_reads_the_same_file_from_a_slice() {
    let (_image, bytes) = fixture();
    let volume = BorrowedExt4Volume::open_slice(&bytes).expect("open the slice");
    let mounted = BorrowedExt4Volume::mount_slice(&bytes).expect("mount the slice");
    for volume in [&volume, &mounted] {
        let node = volume.lookup("/sub/inner").expect("lookup");
        let mut out = Vec::new();
        assert_eq!(volume.copy_to(&node, &mut out).unwrap(), SUB.len() as u64);
        assert_eq!(out, SUB);
    }
    // The OpenVolume constructor over the same borrowed device agrees.
    let device = SliceDevice::new(&bytes);
    let by_open = <BorrowedExt4Volume<'_> as OpenVolume>::open(device).expect("open via trait");
    let node = by_open.lookup("/hello.txt").expect("lookup");
    let mut out = Vec::new();
    by_open.copy_to(&node, &mut out).unwrap();
    assert_eq!(out, HELLO);
}

#[test]
fn a_slice_that_is_not_an_image_is_refused() {
    let zeros = vec![0u8; 8192];
    assert!(BorrowedFilesystem::open_slice(&zeros).is_err());
    assert!(BorrowedFilesystem::open_slice(&[]).is_err());
    assert!(BorrowedExt4Volume::open_slice(&zeros).is_err());
    assert!(BorrowedExt4Volume::open_slice(&[]).is_err());
}
