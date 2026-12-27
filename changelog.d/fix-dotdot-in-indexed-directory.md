### Fixed

- **`..` is found in every indexed directory.** An index root that still held
  the old directory-block tail's bytes was checked against the wrong checksum
  and skipped, so a path through `..`, such as a relative symlink's target,
  was reported as not found.
