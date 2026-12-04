### Fixed

- **Without a journal, a write's new extent tree blocks reach the disk before
  anything that points at them.** The commit wrote its blocks in block-number
  order, so the inode or a parent index node could land before the new leaf it
  names. A power cut between them left a pointer to stale bytes: the next read
  failed on the extent header, and `e2fsck` would clear the node along with the
  data it mapped. The blocks a commit allocates now go first and are flushed
  before the rest (#695). A cut inside a leaf split can still leave the moved
  extents mapped twice (#704).
