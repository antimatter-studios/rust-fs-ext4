### Fixed

- **Without a journal, a new file's or directory's inode is marked in use and
  written before the directory entry that names it.** On a volume without a
  journal, a power cut during a create or mkdir could leave the new name on
  the disk while the inode bitmap still showed its inode as free and the inode
  itself was never written. `e2fsck` reported the entry as pointing at an
  unused inode, and the next create could hand the same inode to a second
  name, so two files shared one inode and writing either overwrote the other.
  The inode bitmap with only the new inodes added, and the new inodes' table
  entries, now reach the disk before the directory block, and inodes a
  commit frees are marked free only after the entries that named them are
  gone. A power cut during a create, mkdir, unlink or rmdir now leaves at
  worst a leaked inode, or a name on a cleared inode that is still marked in
  use, which `e2fsck` clears; never one inode with two names (#711).
