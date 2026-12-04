### Fixed

- On volumes without a journal, an extent-tree split during a file write,
  fallocate, or directory growth preserves either the old or the new mapping
  after a power cut. Both halves of a split leaf or index node are written to
  new blocks before the parent switches to them. The old nodes stay allocated
  until that switch is durable (#704).
