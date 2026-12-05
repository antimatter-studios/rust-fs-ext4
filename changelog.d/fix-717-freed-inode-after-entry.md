### Fixed

- **Without a journal, a power cut during an unlink, rmdir or rename over an
  existing name no longer leaves the name on a cleared inode.** The freed
  inode's table entry used to go out with the directory block that drops its
  name, in block-number order, so a cut between the two left the name pointing
  at an inode already wiped. `e2fsck` reported the entry as pointing at a
  deleted inode, and until it ran the name could be neither removed (`Stale`)
  nor created again (`AlreadyExists`). The freed inode's table entry now
  reaches the disk only after every directory block that named it, and an
  inode table block that also holds a new or changed inode goes out twice:
  first with only those inodes changed, then whole. A cut now leaves at worst an
  inode and its blocks that nothing names, which `e2fsck` frees or moves to
  `/lost+found` (#717).
