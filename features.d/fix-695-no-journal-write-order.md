## Writing

| Without a journal: a commit's new blocks are written and flushed before the blocks that point at them, so a cut leaves no pointer to an unwritten extent block | Supported | Unreleased (#702) | #695 | `src/fs/no_journal_write_order.rs` |
