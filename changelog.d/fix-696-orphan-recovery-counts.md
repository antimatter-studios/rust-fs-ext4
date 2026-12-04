### Fixed

- **Orphan recovery cut short on a volume without a journal no longer leaves
  the free counts too high or blocks held by nothing.** A retry after a cut
  that had written a group descriptor but not the inode table credited the
  orphan's blocks and inode a second time. When the orphan's blocks sat in a
  later group than its inode, a cut could zero the inode before that group's
  bitmap was written, so the retry had nothing left to free and the blocks
  stayed allocated with nothing naming them. A free count that is too high can
  let a later allocation take blocks still in use. Recovery now writes the
  bitmaps and descriptors before the inode and the superblock, sets each
  group's free counts from the bitmaps it updates, and sets the superblock's
  totals from the sum over the group descriptors, so a retry ends with the
  same counts however much of the earlier attempt reached the disk (#696).
- **Orphan recovery retried after a cut no longer drops a shared xattr
  block's reference twice.** Without a journal, a retry after a cut that had
  written the orphan's shared xattr block but not cleared the orphan lowered
  the block's reference count again, and at a count of one freed the block
  under the file still using it. A retry now takes the count from the inodes
  that still name the block, and the block is written before the orphan's
  inode, so the count ends right whatever the cut (#706).
