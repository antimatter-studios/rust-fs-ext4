### Fixed

- **`verify` claims each inode's external xattr block.** A consistent volume whose inodes own external xattr blocks no longer reports them as allocated but unclaimed, and shared xattr blocks are accepted; EA inodes and fast symlinks have theirs claimed without reading their inline bytes as block maps.
