## Writing

| Without a journal: a commit's new blocks are written and flushed before the blocks that point at them, so a cut leaves no pointer to an unwritten extent block | Partial: a cut inside a leaf split can map extents twice (#704) | Unreleased (#702) | #704 | `src/fs/no_journal_write_order.rs` |
