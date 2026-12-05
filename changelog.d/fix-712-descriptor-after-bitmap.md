### Fixed

- **Without a journal, a group descriptor never counts freed blocks or inodes
  that the bitmap on disk does not yet free.** A write that freed blocks, or an
  unlink that freed an inode, sent the group's descriptor, with the higher free
  count and the new bitmap checksum, before the bitmap, so every cut between
  them left the descriptor ahead of its bitmap. The descriptor now goes out
  first describing only the allocations, and counts the frees after the bitmap
  is on disk. Two blocks cannot land together without a journal: at the one cut
  between the bitmap and its descriptor, the descriptor still describes the
  bitmap before the frees. Its free count only leaks the freed space, but on a
  `metadata_csum` volume its bitmap checksum does not match, so the kernel
  reports that group's bitmap as corrupt until `e2fsck -p` rewrites it (#712).
