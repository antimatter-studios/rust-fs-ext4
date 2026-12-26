### Added

- **An ext4 image opens from a borrowed `&[u8]` without copying it.**
  `SliceDevice<'a>` is a public block device over a slice, and
  `BorrowedFilesystem<'a>` (`open_slice` / `mount_slice`) and
  `BorrowedExt4Volume<'a>` (`open_slice` / `mount_slice`) read the image in
  place, with the lifetime keeping the handle from outliving the bytes.
