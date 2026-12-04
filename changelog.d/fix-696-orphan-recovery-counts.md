### Fixed

- **Orphan recovery cut short on a volume without a journal no longer leaves
  the free counts too high.** A retry after a cut that had written the group
  descriptor but not the inode table credited the orphan's blocks and inode a
  second time, and a free count that is too high can let a later allocation
  take blocks still in use. Recovery now sets each group's free block and
  inode counts from the bitmaps it updates, and the superblock's totals from
  the sum over the group descriptors, so a retry ends with the same counts
  however much of the earlier attempt reached the disk (#696).
