//! rust-fs-core's salvage conformance set (`fs_core::layers::conformance::
//! salvage`) run against [`Ext4Adapter`], and the strict API it is judged
//! beside: [`Ext4Volume::open`] and the file layer reading every file.
//!
//! The images are volumes this crate's `mkfs` makes and its write path
//! fills, in sparse scratch images on disk: a healthy one holding a deleted
//! inode the way the kernel leaves one (no links, `i_dtime` set, checksum
//! valid), and damaged cases, each an overlay of patches over a healthy
//! image with the evidence the set requires it to show:
//!
//! - a primary superblock with a wrong magic number: a `Signature` finding;
//! - a file's inode with a broken checksum: a candidate whose integrity
//!   failed;
//! - a fragmented file's extent leaf zeroed: a walk that ends early;
//! - a directory's block zeroed: a `Malformed` finding;
//! - an inode table block that cannot be read: an `Unreadable` finding.
//!
//! The set runs over sources (`run_sources`), so no image, healthy or
//! damaged, is ever held in memory.
//!
//! No tools and no VM: the kernel-made images are judged by
//! `tests/layers_oracle.rs`.

use fs_core::layers::conformance::salvage::{
    run_sources, DamagedSource, Evidence, Overlay, SourceDriver,
};
use fs_core::layers::{
    AlternateCopySource, DamageKind, Extent, FileAPI, Integrity, NodeKind, OpenVolume,
    PrimitiveAPI, SalvageAdapter, Structure, StructureRole, VolumeAPI,
};
use fs_core::BlockRead;
use fs_ext4::checksum::Checksummer;
use fs_ext4::features::FsFlavor;
use fs_ext4::layers::{Ext4Adapter, Ext4Volume, LayerError};
use fs_ext4::mkfs::format_filesystem_with_flavor;
use fs_ext4::salvage;
use fs_ext4_test_support::ScratchImage;
use std::sync::Arc;

use crate::image_device::ImageDev;

/// A scratch image, read-only, as a salvage source. It holds the image
/// alive for as long as any source over it is.
struct Source(Arc<ImageDev>);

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

fn source_of(image: &Arc<ImageDev>) -> Arc<dyn BlockRead> {
    Arc::new(Source(image.clone()))
}

/// `len` bytes of `source` from `offset`.
fn bytes_at(source: &dyn BlockRead, offset: u64, len: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    source.read_at(offset, &mut bytes).unwrap();
    bytes
}

fn pattern(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(37) ^ seed)
        .collect()
}

/// The healthy image, and the inode numbers the damaged cases aim at.
struct Built {
    image: Arc<ImageDev>,
    file: u32,
    fragmented: u32,
    dir: u32,
}

/// 8 MiB of 1 KiB-block ext4 (one group, metadata_csum): a few files, a
/// directory, a symlink, a fragmented file, and a deleted inode.
fn build() -> Built {
    let image = ImageDev::new("layers-conformance", 8 << 20);
    format_filesystem_with_flavor(
        &*image,
        Some("layers"),
        Some([3; 16]),
        8 << 20,
        1024,
        FsFlavor::Ext4,
    )
    .unwrap();
    let (file, fragmented, dir, doomed) = {
        let fs = fs_ext4::Filesystem::mount(image.clone()).unwrap();
        let file = fs.apply_create("/file", 0o644).unwrap();
        fs.apply_pwrite("/file", 0, &pattern(1, 3000)).unwrap();
        let dir = fs.apply_mkdir("/dir", 0o755).unwrap();
        for i in 0..4 {
            let path = format!("/dir/f{i}");
            fs.apply_create(&path, 0o644).unwrap();
            fs.apply_pwrite(&path, 0, &pattern(i as u8, 700 * (i + 1)))
                .unwrap();
        }
        fs.apply_symlink("dir/f0", "/link").unwrap();
        let fragmented = fs.apply_create("/fragmented", 0o644).unwrap();
        fs.apply_create("/pad", 0o644).unwrap();
        for i in 0..8u64 {
            fs.apply_pwrite("/fragmented", i * 1024, &pattern(i as u8, 1024))
                .unwrap();
            fs.apply_pwrite("/pad", i * 1024, &pattern(0xAA, 1024))
                .unwrap();
        }
        let doomed = fs.apply_create("/doomed", 0o644).unwrap();
        // Deleted, its map kept: what an older kernel or another writer
        // leaves, and what deleted-extent recovery is for.
        fs.apply_pwrite("/doomed", 0, &pattern(9, 2500)).unwrap();
        (file, fragmented, dir, doomed)
    };
    let at = inode_at(&*source_of(&image), doomed);
    let kept = image.read(at.start, (at.end - at.start) as usize);
    fs_ext4::Filesystem::mount(image.clone())
        .unwrap()
        .apply_unlink("/doomed")
        .unwrap();
    image.write(at.start, &kept);
    delete_like_the_kernel(&image, doomed);
    Built {
        image,
        file,
        fragmented,
        dir,
    }
}

/// Where inode `ino`'s bytes are.
fn inode_at(source: &dyn BlockRead, ino: u32) -> std::ops::Range<u64> {
    let sb = salvage::find_superblock(source)
        .unwrap()
        .superblock
        .unwrap();
    let descriptors = salvage::group_descriptors(source, &sb, 0);
    let record = salvage::read_inode(source, &sb, &descriptors, ino).unwrap();
    let start = record.location.offset;
    start..start + record.location.length
}

/// The kernel deletes an inode by removing its entry and setting `i_dtime`
/// with no links left, keeping its mode (`tests/salvage_verbs_oracle.rs`).
/// The crate's unlink clears the slot instead, so the caller puts the
/// inode's bytes back and this marks them deleted, checksum recomputed.
fn delete_like_the_kernel(image: &Arc<ImageDev>, ino: u32) {
    let source = source_of(image);
    let at = inode_at(&*source, ino);
    let mut raw = image.read(at.start, (at.end - at.start) as usize);
    raw[0x1A..0x1C].copy_from_slice(&0u16.to_le_bytes()); // i_links_count
    raw[0x14..0x18].copy_from_slice(&1_700_000_000u32.to_le_bytes()); // i_dtime
    let sb = salvage::find_superblock(&*source)
        .unwrap()
        .superblock
        .unwrap();
    let generation = u32::from_le_bytes(raw[0x64..0x68].try_into().unwrap());
    if let Some((lo, hi)) =
        Checksummer::from_superblock(&sb).compute_inode_checksum(ino, generation, &raw)
    {
        raw[0x7C..0x7E].copy_from_slice(&lo.to_le_bytes());
        raw[0x82..0x84].copy_from_slice(&hi.to_le_bytes());
    }
    image.write(at.start, &raw);
}

struct Ext4;

impl SourceDriver for Ext4 {
    type Adapter = Ext4Adapter;
    type StrictError = LayerError;

    fn salvage(&self, source: &dyn BlockRead) -> Ext4Adapter {
        let sb = salvage::find_superblock(source)
            .ok()
            .and_then(|copy| copy.superblock)
            .or_else(|| {
                salvage::find_superblock(&*source_of(&build().image))
                    .ok()?
                    .superblock
            })
            .unwrap();
        Ext4Adapter::new(sb)
    }

    fn strict(&self, source: Arc<dyn BlockRead>) -> Result<(), LayerError> {
        let volume = Ext4Volume::open(source)?;
        if !volume.health()?.is_clean() {
            return Err(LayerError::Ext4(fs_ext4::Error::Corrupt(
                "the volume reports damage",
            )));
        }
        let mut pending = vec![volume.root()?];
        while let Some(dir) = pending.pop() {
            for entry in volume.read_dir(&dir)? {
                match entry.kind {
                    NodeKind::Directory => pending.push(entry.node),
                    NodeKind::File => {
                        volume.copy_to(&entry.node, &mut std::io::sink())?;
                    }
                    _ => {
                        volume.metadata(&entry.node)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn healthy(&self) -> Arc<dyn BlockRead> {
        source_of(&build().image)
    }

    /// Each case overlays its damage on an image of its own, as the cases
    /// were patched copies of their own build before.
    fn damaged(&self, _healthy: &Arc<dyn BlockRead>) -> Vec<DamagedSource> {
        let built = build();
        let source = source_of(&built.image);
        let overlay = |offset: u64, bytes: Vec<u8>| -> Arc<dyn BlockRead> {
            Arc::new(Overlay::new(source.clone()).patch(offset, bytes))
        };

        let ctime = inode_at(&*source, built.file).start + 0x20; // i_ctime
        let flipped = bytes_at(&*source, ctime, 1)[0] ^ 0xFF;

        let adapter = Ext4.salvage(&*source);
        let sb = adapter.native().superblock().clone();
        let descriptors = salvage::group_descriptors(&*source, &sb, 0);
        let leaf = {
            let record =
                salvage::read_inode(&*source, &sb, &descriptors, built.fragmented).unwrap();
            let map = salvage::map_inode(&*source, &sb, &record);
            assert!(
                !map.map_blocks.is_empty(),
                "the fragmented file has no leaf"
            );
            map.map_blocks[0] * 1024
        };
        let dir_block = {
            let record = salvage::read_inode(&*source, &sb, &descriptors, built.dir).unwrap();
            salvage::read_directory(&*source, &sb, &record).blocks[0]
                .1
                .offset
        };
        let table = inode_at(&*source, built.file).start / 1024 * 1024;

        vec![
            DamagedSource::new(
                "primary superblock magic",
                overlay(1024 + 0x38, vec![0u8, 0]),
                Evidence::Damage(DamageKind::Signature),
            ),
            DamagedSource::new(
                "inode checksum",
                overlay(ctime, vec![flipped]),
                Evidence::FailedCandidate,
            ),
            DamagedSource::new(
                "extent leaf zeroed",
                overlay(leaf, vec![0u8; 1024]),
                Evidence::BrokenWalk,
            ),
            DamagedSource::new(
                "directory block zeroed",
                overlay(dir_block, vec![0u8; 1024]),
                Evidence::Damage(DamageKind::Malformed),
            ),
            DamagedSource::new(
                "inode table block unreadable",
                source.clone(),
                Evidence::Damage(DamageKind::Unreadable),
            )
            .unreadable(Extent::new(table, 1024)),
        ]
    }
}

#[test]
fn the_salvage_adapter_conforms() {
    run_sources(&Ext4).assert_conforms();
}

#[test]
fn the_adapter_lacks_nothing() {
    let built = build();
    let adapter = Ext4.salvage(&*source_of(&built.image));
    assert!(adapter.capabilities().missing.is_empty());
}

/// Geometry hypotheses: every superblock copy that parses, sound ones
/// first, each building an adapter that agrees with the volume's own.
#[test]
fn every_parseable_superblock_copy_is_a_hypothesis() {
    use fs_core::layers::PrimitiveAPI;
    // Two groups of 2 KiB blocks, so a backup exists in group 1.
    let image = ImageDev::new("layers-hypotheses", 64 << 20);
    format_filesystem_with_flavor(&*image, None, Some([4; 16]), 64 << 20, 2048, FsFlavor::Ext4)
        .unwrap();
    let label = image.read(1024 + 0x78, 1)[0];
    image.write(1024 + 0x78, &[label ^ 0xFF]); // the primary's label: its checksum fails
    let volume = Ext4Volume::open_for_salvage(Source(image)).unwrap();
    let hypotheses = volume.hypotheses().unwrap();
    assert_eq!(hypotheses.len(), 2, "{hypotheses:?}");
    assert!(
        hypotheses[0].sound && hypotheses[0].group == 1,
        "{hypotheses:?}"
    );
    assert!(
        !hypotheses[1].sound && hypotheses[1].group == 0,
        "{hypotheses:?}"
    );
    for hypothesis in &hypotheses {
        let salvage = volume.salvage_with(hypothesis).unwrap();
        assert!(!salvage.all_candidates().unwrap().is_empty());
    }
}

/// A directory block destroyed in place is listed as alternate copies from
/// the journal ring through the shared primitive layer, newest first, and
/// each copy reads through the salvage verb.
#[test]
fn a_damaged_directory_block_lists_its_journal_copies() {
    let image = ImageDev::new("alternate-copies", 8 << 20);
    format_filesystem_with_flavor(
        &*image,
        Some("alternate-copies"),
        Some([5; 16]),
        8 << 20,
        1024,
        FsFlavor::Ext3,
    )
    .unwrap();
    let dir = {
        let fs = fs_ext4::Filesystem::mount(image.clone()).unwrap();
        let dir = fs.apply_mkdir("/d", 0o755).unwrap();
        for i in 0..4 {
            let path = format!("/d/f{i}");
            fs.apply_create(&path, 0o644).unwrap();
        }
        dir
    };
    let (location, block, block_size) = {
        let source = source_of(&image);
        let sb = salvage::find_superblock(&*source)
            .unwrap()
            .superblock
            .unwrap();
        let descriptors = salvage::group_descriptors(&*source, &sb, 0);
        let record = salvage::read_inode(&*source, &sb, &descriptors, dir).unwrap();
        let blocks = salvage::read_directory(&*source, &sb, &record);
        let location = blocks.blocks[0].1;
        let block_size = u64::from(sb.block_size());
        (location, location.offset / block_size, block_size)
    };
    let expected = {
        let source = source_of(&image);
        let sb = salvage::find_superblock(&*source)
            .unwrap()
            .superblock
            .unwrap();
        let scan = salvage::scan_journal(&*source, &sb).unwrap();
        scan.copies_of(block)
            .into_iter()
            .map(|copy| {
                (
                    copy.location.offset,
                    copy.location.length,
                    u64::from(copy.sequence),
                )
            })
            .collect::<Vec<_>>()
    };
    assert!(
        !expected.is_empty(),
        "the journal holds no copy of directory block {block}"
    );
    image.write(location.offset, &vec![0u8; block_size as usize]);
    let volume = Ext4Volume::open_for_salvage(Source(image.clone())).unwrap();
    let structure = Structure {
        name: format!("directory block {block} of /d"),
        role: StructureRole::Directory,
        location: Extent::new(location.offset, location.length),
        copy: 0,
        integrity: Integrity::Failed,
    };
    let listed = volume.alternate_copies(&structure).unwrap();
    assert!(
        !listed.is_empty(),
        "the layer lists no alternate copy of the damaged directory block"
    );
    assert_eq!(listed.len(), expected.len(), "{listed:?}");
    assert_eq!(listed[0].location.offset, expected[0].0);
    let salvage = volume.salvage().unwrap();
    for (copy, &(offset, length, sequence)) in listed.iter().zip(&expected) {
        assert_eq!(copy.source, AlternateCopySource::Journal);
        assert_eq!(copy.location.offset, offset);
        assert_eq!(copy.location.length, length);
        assert_eq!(copy.sequence, Some(sequence));
        assert_eq!(copy.recorded_at, None);
        let mut through_extent = vec![0u8; length as usize];
        let read = salvage
            .read_extent(copy.location, 0, &mut through_extent)
            .unwrap();
        assert_eq!(read, through_extent.len());
        let mut stored = vec![0u8; length as usize];
        volume.source().read_at(offset, &mut stored).unwrap();
        assert_eq!(through_extent, stored);
    }
}
