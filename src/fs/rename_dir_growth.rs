//! A rename whose new name does not fit in the directory's blocks grows the
//! directory by one, inside the rename's transaction. When that growth is
//! the fifth extent, the four-extent root in `i_block` is promoted to depth
//! 1, and the new leaf node exists only in the transaction until it
//! commits. The same transaction then removes the old name, and has to find
//! the directory's blocks through the promoted tree as staged: read from
//! the device, the leaf is not there yet.

use super::*;
use crate::features::FsFlavor;
use crate::test_image::ImageDev as Image;

const BS: u64 = 4096;

fn volume() -> Arc<Image> {
    let dev = Image::new("rename-dir-growth", 16 << 20);
    crate::mkfs::format_filesystem_with_flavor(
        dev.as_ref(),
        None,
        Some([7; 16]),
        16 << 20,
        BS as u32,
        FsFlavor::Ext4,
    )
    .unwrap();
    dev
}

/// The depth of `path`'s extent tree, from the header in its `i_block`.
fn depth(fs: &Filesystem, path: &str) -> u16 {
    let ino = fs.lookup_path_bytes(path.as_bytes()).unwrap();
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    crate::extent::ExtentHeader::parse(&inode.block)
        .unwrap()
        .depth
}

/// Each file is created under a staging name, given a block of data (so
/// the directory's own blocks are not contiguous and each takes an extent
/// of its own), then renamed to a longer final name, until the directory
/// has outgrown the four extents `i_block` holds.
#[test]
fn a_rename_that_promotes_the_directory_root_finds_the_old_name() {
    let dev = volume();
    let fs = Filesystem::mount(dev.clone()).unwrap();
    fs.apply_mkdir("/m", 0o755).unwrap();
    let mut renamed = 0;
    for i in 0..1500 {
        let stage = format!("/m/.stage_file_with_a_longish_name_{i}");
        let last = format!("/m/file_with_a_longish_name_{i}.txt");
        fs.apply_create(&stage, 0o644).unwrap();
        fs.apply_pwrite(&stage, 0, &[1; BS as usize]).unwrap();
        fs.apply_rename(&stage, &last, false)
            .unwrap_or_else(|e| panic!("rename {i} after {renamed} renames: {e}"));
        renamed += 1;
        if depth(&fs, "/m") >= 1 && i % 64 == 63 {
            break;
        }
    }
    assert!(
        depth(&fs, "/m") >= 1,
        "the directory never outgrew its inline extent root, so the promotion was not exercised"
    );
    drop(fs);
    let fs = Filesystem::mount(dev).unwrap();
    for i in 0..renamed {
        assert!(
            fs.lookup_path_bytes(format!("/m/file_with_a_longish_name_{i}.txt").as_bytes())
                .is_ok(),
            "file {i} missing after remount"
        );
        assert!(fs
            .lookup_path_bytes(format!("/m/.stage_file_with_a_longish_name_{i}").as_bytes())
            .is_err());
    }
}
