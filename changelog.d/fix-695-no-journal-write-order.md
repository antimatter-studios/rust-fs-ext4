### Fixed

- **Without a journal, a write's new extent tree blocks reach the disk before
  anything that points at them.** The commit wrote its blocks in block-number
  order, so the inode or a parent index node could land before the new leaf it
  names. A power cut between them left a pointer to stale bytes: the next read
  failed on the extent header, and `e2fsck` would clear the node along with the
  data it mapped. The blocks a commit allocates now go first and are flushed
  before the rest. A punch that moves the extent root into a new leaf no longer
  takes that leaf from the blocks it frees, which the inode on disk still maps,
  and a block bitmap is written whole only after the pointers, so a cut never
  leaves blocks the file still maps marked free. A descriptor that clears
  `BLOCK_UNINIT` or `INODE_UNINIT` now reaches the disk before anything that
  points into its group: written after, a cut left a file's new block or a
  new directory's inode in a group every reader took for empty, and the next
  write handed it out again (#695). A cut inside a leaf
  split can still leave the moved extents mapped twice (#704).
