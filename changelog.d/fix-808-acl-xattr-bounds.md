### Fixed

- **Fast symlinks owning xattr blocks no longer have their target read as a block map.** `verify` skips fast symlinks with an external xattr block, and unlink no longer frees blocks named by the target text when `i_blocks` includes an EA-inode xattr charge.
