### Fixed

- **Without a journal, rmdir no longer lowers a group's used-directories count
  before the inode bitmap frees the directory.** The group descriptor that went
  out ahead of the inode bitmap already left the removed directory out of
  `bg_used_dirs_count`, so a cut between them left a count lower than the
  directories the bitmap on disk still held. The kernel does not check this
  count at mount and `e2fsck -p` corrects it, but the descriptor now keeps the
  directory in its count until the bitmap that frees it is on disk (#719).
