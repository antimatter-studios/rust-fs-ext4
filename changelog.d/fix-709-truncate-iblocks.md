### Fixed

- **A truncated file recovered from the orphan list after a cut keeps the
  right `i_blocks`.** Without a journal, recovery of a file truncated with its
  links kept set `i_blocks` to the old count less the blocks it freed. A retry
  after a cut that had written the file's extent leaf and bitmaps but not its
  inode freed nothing and kept the old count, which `e2fsck` reports as
  "i_blocks is X, should be Y". Recovery now sets `i_blocks` from what the
  file holds after the truncate: its data blocks, its extent tree blocks, its
  xattr block and the blocks of any xattr value held in an EA inode, which are
  charged to the file that owns the value (#709).

### Added

- **`fsck.ext4` and `Filesystem::audit` report an `i_blocks` that does not
  count the blocks an inode holds** (`blocks_count`, with both values in the
  inode's own units). It is reported, not repaired (#709).
