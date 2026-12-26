### Fixed

- **`FileAPI::read_dir` skips stale directory entries.** An entry naming a
  stale inode (unallocated, reserved or out-of-range, zero mode or link
  count, or a bad generation) no longer fails the whole directory listing;
  the readable entries are still returned.
