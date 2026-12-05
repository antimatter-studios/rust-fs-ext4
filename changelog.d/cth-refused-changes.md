### Fixed

- A file whose blocks are the superblock, the descriptors, a bitmap, an inode table, the journal, the resize inode, a quota file or the orphan file, or lie past the volume's end, is not freed or written into, and no new file is given such a block.
- A block or inode bitmap that fails its checksum is not changed, by a crash recovery neither, and an inode still in use that the bitmap calls free is not given out. The error, `Error::NeedsCheck`, says to run a file system check. After a power cut a volume without a journal can need one before its next change.
- A name for a reserved or free inode can no longer be renamed over, replaced, truncated, punched or given attributes.
- A write, punch, preallocation or shortening refuses an extent node that fails its checksum.
- A zero range is one transaction: one that is refused keeps the data, and it can be longer than one extent. One longer than the free space is refused at once.
- A preallocated or zeroed part of a file can be written however many pieces the file has; it was refused as unsupported where the split pieces did not fit the inode.
- A write into block 2^32 - 1 is refused as too large, and no room for an extent tree block is no space instead of corruption.
- A write longer than one commit that does not fit writes nothing.
- `fs.ext4 write` of a new file and `fs.ext4 mkdir --parents` that do not fit leave the image byte for byte as it was.

### Changed

- A block or inode bitmap that fails its checksum is now `Error::NeedsCheck`, not `Error::BadChecksum { what: "group bitmap" }`; both map to EIO.
