### Fixed

- On volumes without a journal, punching a hole in a file whose extent tree
  has more than one leaf preserves either the old or the new file after a
  power cut. The repacked tree is written to new blocks before the inode
  switches to it, and the old nodes are freed only after that switch, so a
  cut can no longer leave a tree that maps neither file (#710).
