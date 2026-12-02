//! Where an extent block's checksum goes: right after the block's last entry slot
//! (`eh_max`), which is the block's last four bytes only where a whole number of
//! entries fits. In 2, 8 and 32 KiB blocks it is four bytes earlier.
//!
//! The place and the sum are worked out here from the format, on volumes in memory, so
//! no tool or guest is needed. `tests/extent_block_checksum_oracle.rs` asks e2fsprogs.

use fs_ext4::block_io::BlockDevice;
use fs_ext4::checksum::linux_crc32c;
use fs_ext4::{Error, Filesystem};
use std::sync::{Arc, Mutex};

const SIZES: [u32; 7] = [1024, 2048, 4096, 8192, 16384, 32768, 65536];

struct Mem(Mutex<Vec<u8>>);

impl BlockDevice for Mem {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_ext4::Result<()> {
        let bytes = self.0.lock().unwrap();
        let at = offset as usize;
        let from = bytes.get(at..at + buf.len()).ok_or(Error::OutOfBounds)?;
        buf.copy_from_slice(from);
        Ok(())
    }
    fn write_at(&self, offset: u64, buf: &[u8]) -> fs_ext4::Result<()> {
        let mut bytes = self.0.lock().unwrap();
        let at = offset as usize;
        let to = bytes
            .get_mut(at..at + buf.len())
            .ok_or(Error::OutOfBounds)?;
        to.copy_from_slice(buf);
        Ok(())
    }
    fn size_bytes(&self) -> u64 {
        self.0.lock().unwrap().len() as u64
    }
    fn is_writable(&self) -> bool {
        true
    }
    fn flush(&self) -> fs_ext4::Result<()> {
        Ok(())
    }
}

fn volume(bs: u32) -> Arc<Mem> {
    let bytes = (bs as usize * 8192).clamp(8 << 20, 64 << 20);
    let disk = Arc::new(Mem(Mutex::new(vec![0; bytes])));
    fs_ext4::mkfs::format_filesystem(&*disk, None, Some([7; 16]), bytes as u64, bs).unwrap();
    disk
}

fn mount(disk: &Arc<Mem>) -> Filesystem {
    Filesystem::mount(disk.clone() as Arc<dyn BlockDevice>).unwrap()
}

/// The extent block an inode's root names first, and the sum it should carry: its
/// place, what is there, and what the format says.
struct Found {
    at: u64,
    place: usize,
    stored: u32,
    right: u32,
}

fn found(fs: &Filesystem, disk: &Mem, ino: u32) -> Found {
    let (inode, _) = fs.read_inode_verified(ino).unwrap();
    let root = &inode.block;
    assert_eq!(root[..2], [0x0a, 0xf3]);
    assert!(root[6] > 0, "inode {ino} has no extent block");
    let leaf = u64::from(u32::from_le_bytes(root[16..20].try_into().unwrap()));
    let bs = fs.sb.block_size();
    let at = leaf * u64::from(bs);
    let mut block = vec![0; bs as usize];
    disk.read_at(at, &mut block).unwrap();
    let slots = usize::from(u16::from_le_bytes([block[4], block[5]]));
    assert_eq!(slots, (bs as usize - 12 - 4) / 12);
    let place = 12 + 12 * slots;
    let sum = [
        &ino.to_le_bytes()[..],
        &inode.generation.to_le_bytes(),
        &block[..place],
    ]
    .iter()
    .fold(fs.csum.seed, |c, part| linux_crc32c(c, part));
    let stored = u32::from_le_bytes(block[place..place + 4].try_into().unwrap());
    Found {
        at,
        place,
        stored,
        right: sum,
    }
}

/// `/f`, in six separate pieces.
fn six_pieces(fs: &Filesystem) -> u32 {
    let ino = fs.apply_create("/f", 0o644).unwrap();
    let bs = u64::from(fs.sb.block_size());
    for n in 0..6 {
        fs.apply_pwrite("/f", n * 4 * bs, &[b'a' + n as u8; 100])
            .unwrap();
    }
    ino
}

/// `/d`, whose blocks have a file's between them.
fn scattered_folder(fs: &Filesystem) -> u32 {
    let dir = fs.apply_mkdir("/d", 0o755).unwrap();
    let bs = fs.sb.block_size() as usize;
    let hold = fs.apply_create("/hold", 0o644).unwrap();
    let mut size = 0;
    let mut grown = 0;
    for n in 0..40_000 {
        fs.apply_create_at(dir, format!("{n:0>200}").as_bytes(), 0o644)
            .unwrap();
        let now = fs.read_inode_verified(dir).unwrap().0.size;
        if now != size {
            size = now;
            grown += 1;
            if grown == 8 {
                break;
            }
            let end = fs.read_inode_verified(hold).unwrap().0.size;
            fs.apply_pwrite("/hold", end, &vec![1; bs]).unwrap();
        }
    }
    dir
}

fn assert_right(fs: &Filesystem, disk: &Mem, ino: u32, what: &str) {
    let f = found(fs, disk, ino);
    assert_eq!(
        f.stored, f.right,
        "{what}: the sum at byte {} of the extent block",
        f.place
    );
}

#[test]
fn a_files_extent_block_has_its_checksum_after_its_last_slot() {
    for bs in SIZES {
        let disk = volume(bs);
        let fs = mount(&disk);
        let ino = six_pieces(&fs);
        fs.finish().unwrap();
        let fs = mount(&disk);
        assert_right(&fs, &disk, ino, &format!("{bs}-byte blocks, written"));

        // Every other way the block is written.
        let b = u64::from(bs);
        fs.apply_fallocate_punch_hole(ino, 4 * b, b).unwrap();
        fs.apply_pwrite("/f", 40 * b, b"more").unwrap();
        fs.finish().unwrap();
        let fs = mount(&disk);
        assert_right(&fs, &disk, ino, &format!("{bs}-byte blocks, punched"));
        fs.apply_fallocate_keep_size(ino, 60 * b, b).unwrap();
        fs.finish().unwrap();
        let fs = mount(&disk);
        assert_right(&fs, &disk, ino, &format!("{bs}-byte blocks, reserved"));
        fs.apply_truncate_shrink(ino, 30 * b).unwrap();
        fs.finish().unwrap();
        let fs = mount(&disk);
        assert_right(&fs, &disk, ino, &format!("{bs}-byte blocks, shortened"));
    }
}

#[test]
fn a_folders_extent_block_has_its_checksum_after_its_last_slot() {
    for bs in [1024, 2048, 4096, 8192] {
        let disk = volume(bs);
        let fs = mount(&disk);
        let dir = scattered_folder(&fs);
        fs.finish().unwrap();
        let fs = mount(&disk);
        assert_right(&fs, &disk, dir, &format!("{bs}-byte blocks, folder"));
    }
}

/// Make `/f`'s extent block what `writer` would have left: `true` the format's own
/// place for the sum, `false` the end of the block, where this driver used to put it.
fn rewrite(disk: &Arc<Mem>, ino: u32, after_slots: bool) {
    let fs = mount(disk);
    let f = found(&fs, disk, ino);
    let bs = fs.sb.block_size() as usize;
    let generation = fs.read_inode_verified(ino).unwrap().0.generation;
    let mut block = vec![0; bs];
    disk.read_at(f.at, &mut block).unwrap();
    block[f.place..].fill(0);
    let place = if after_slots { f.place } else { bs - 4 };
    let sum = [
        &ino.to_le_bytes()[..],
        &generation.to_le_bytes(),
        &block[..place],
    ]
    .iter()
    .fold(fs.csum.seed, |c, part| linux_crc32c(c, part));
    block[place..place + 4].copy_from_slice(&sum.to_le_bytes());
    fs.finish().unwrap();
    disk.write_at(f.at, &block).unwrap();
}

#[test]
fn a_file_is_read_and_changed_wherever_its_writer_put_the_checksum() {
    for bs in SIZES {
        for after_slots in [true, false] {
            let disk = volume(bs);
            let fs = mount(&disk);
            let ino = six_pieces(&fs);
            fs.finish().unwrap();
            rewrite(&disk, ino, after_slots);

            let what = format!("{bs}-byte blocks, after the slots: {after_slots}");
            let fs = mount(&disk);
            let b = u64::from(bs);
            for n in 0..6u8 {
                let mut got = [0; 100];
                fs.read_ino(ino, u64::from(n) * 4 * b, &mut got)
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(got, [b'a' + n; 100], "{what}");
            }
            fs.apply_truncate_shrink(ino, 19 * b)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            fs.finish().unwrap();
            assert_right(&mount(&disk), &disk, ino, &what);
        }
    }
}

#[test]
fn a_damaged_extent_block_is_still_refused() {
    for bs in SIZES {
        let disk = volume(bs);
        let fs = mount(&disk);
        let ino = six_pieces(&fs);
        fs.finish().unwrap();
        let at = found(&mount(&disk), &disk, ino).at;
        disk.write_at(at + 100, &[0xff]).unwrap();
        let fs = mount(&disk);
        let e = fs.read_ino(ino, 0, &mut [0; 100]);
        assert!(
            matches!(e, Err(Error::BadChecksum { .. })),
            "{bs}-byte blocks: {e:?}"
        );
    }
}
