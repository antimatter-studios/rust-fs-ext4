### Fixed

- **A fragmented file or folder written in 2, 8 or 32 KiB blocks is one Linux can read.** On a volume with metadata checksums, a file in more than four pieces keeps its map in a separate block. The driver put that block's checksum four bytes too late in these block sizes, in every release to v0.8.0. Linux refuses such a file and `e2fsck` reports its checksum. The data is intact. Files already written this way are still read here, and the checksum is put right when the file's map is next changed. 1, 4, 16 and 64 KiB blocks were never affected.
