### Fixed

- A file whose blocks are the superblock, the descriptors, a bitmap, an inode table or the journal, or lie past the volume's end, is not freed or written into, and no new file is given such a block.
- A block or inode bitmap that fails its checksum is not changed, and an inode still in use that the bitmap calls free is not given out.
- A name for a reserved or free inode can no longer be renamed over, replaced, truncated, punched or given attributes.
- A write, punch, preallocation or shortening refuses an extent node that fails its checksum.
- A zero range is one transaction: one that is refused keeps the data, and it can be longer than one extent.
- A write longer than one commit that does not fit writes nothing.
- `fs.ext4 write` of a new file and `fs.ext4 mkdir --parents` that do not fit leave the image byte for byte as it was.
