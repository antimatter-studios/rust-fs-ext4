### Fixed

- **A rename that grows its directory past four extents keeps working.**
  When the new name needed a fifth directory block, the growth promoted the
  directory's extent root to depth 1 inside the rename's transaction, and
  removing the old name then read the new leaf from the device, where it was
  not yet written: the rename failed with `corrupt extent tree: bad extent
  header magic` (nothing was written). Directory writers inside a
  transaction now walk the extent tree as the transaction has staged it.
