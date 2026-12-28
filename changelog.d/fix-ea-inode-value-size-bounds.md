### Fixed

- **EA-inode xattr values are bounded before they are read.** An EA inode
  whose `i_size` exceeds the 64 KiB xattr limit or the volume's own size is
  refused as corrupt instead of being allocated whole, allocation failures
  return an error rather than aborting, and a `getxattr` size probe returns
  the validated length without materialising the value.
