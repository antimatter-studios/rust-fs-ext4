### Fixed

- **Without a journal, a group descriptor counts freed blocks only once the
  bitmap that frees them is on disk.** A write that freed blocks sent the
  group's descriptor, with the higher free count and the new bitmap checksum,
  before the block bitmap. A power cut between them left a descriptor that
  did not match its bitmap: a kernel mount marked the group's bitmap corrupt,
  and under `errors=remount-ro` the volume went read-only until `e2fsck`
  repaired it. The descriptor now goes out first describing only the
  allocations, and counts the frees after the bitmap (#712).
