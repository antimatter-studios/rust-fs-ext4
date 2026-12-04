### Fixed

- **Without a journal, a group descriptor never counts freed blocks or inodes
  that the bitmap on disk does not yet free.** A write that freed blocks, or an
  unlink that freed an inode, sent the group's descriptor, with the higher free
  count and the new bitmap checksum, before the bitmap. A power cut between
  them left a descriptor ahead of its bitmap. The descriptor now goes out first
  describing only the allocations, and counts the frees after the bitmap is on
  disk. Two blocks cannot land together without a journal, so a cut right after
  each flushed stage still leaves a descriptor one step behind its bitmap. It
  is behind and never ahead, so the freed space only stays unused, and
  `e2fsck -p` repairs it (#712).
