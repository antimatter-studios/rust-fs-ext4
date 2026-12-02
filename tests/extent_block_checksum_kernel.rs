//! Linux reads a file in six pieces that this crate wrote in 2 KiB blocks, and goes on
//! writing it: the extent block's checksum is where the kernel looks for it
//! (`tests/extent_block_checksum.rs`).

use fs_ext4::block_io::FileDevice;
use fs_ext4::Filesystem;
use std::sync::Arc;

#[test]
fn linux_reads_and_writes_a_file_with_an_extent_block() {
    for bs in [1024u32, 2048, 4096] {
        let path =
            fs_ext4_test_support::temp_path!("fs_ext4_extsum_{bs}_{}.img", std::process::id());
        let bytes = u64::from(bs) * 8192;
        std::fs::File::create(&path)
            .and_then(|f| f.set_len(bytes))
            .unwrap();
        let dev = FileDevice::open_rw(&path).unwrap();
        fs_ext4::mkfs::format_filesystem(&dev, None, None, bytes, bs).unwrap();
        let fs = Filesystem::mount(Arc::new(dev)).unwrap();
        fs.apply_create("/f", 0o644).unwrap();
        for i in 0..6u8 {
            fs.apply_pwrite("/f", u64::from(i) << 16, &[b'a' + i; 100])
                .unwrap();
        }
        fs.finish().unwrap();

        let out = fs_ext4_test_support::guest_kernel_write(
            &path,
            "tr -d '\\0' < $MNT/f | fold -w 100 | cut -c1 | tr -d '\\n'; \
             printf xyz | dd of=$MNT/f bs=1 seek=500000 conv=notrunc status=none; sync",
        );
        assert!(
            out.status.success(),
            "{bs}-byte blocks: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout, b"abcdef", "{bs}-byte blocks");
        fs_ext4_test_support::assert_e2fsck_clean(&path, "after Linux wrote");
        let fs = Filesystem::mount(Arc::new(FileDevice::open_rw(&path).unwrap())).unwrap();
        let ino = fs.lookup_at(2, b"f").unwrap();
        let mut got = [0; 3];
        fs.read_ino(ino, 500_000, &mut got).unwrap();
        assert_eq!(&got, b"xyz", "{bs}-byte blocks");
        drop(fs);
        std::fs::remove_file(&path).unwrap();
    }
}
