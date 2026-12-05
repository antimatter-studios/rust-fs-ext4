### Fixed

- On volumes without a journal, punching a hole in a file whose extent tree
  has more than one leaf preserves either the old or the new file after a
  power cut. The leaves the punch changes, and the index nodes above them,
  are written to new blocks before the inode switches to them, and the old
  nodes are freed only after that switch, so a cut can no longer leave a
  tree that maps neither file (#710). Nodes the punch does not change keep
  their blocks, so a punch needs at most one free block for each level of
  the tree it touches (#718): on a volume without them it fails with "no
  space left on device" (ENOSPC) and changes nothing, where it used to
  succeed.
