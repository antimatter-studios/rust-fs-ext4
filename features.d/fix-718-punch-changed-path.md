## Writing

| Without a journal: a punch copies only the changed path of the extent tree to new blocks, so a one-block punch needs as many free blocks as the tree is deep, and every cut leaves the old or the new file | Supported | Unreleased (#728) | #718 | `src/fs/no_journal_write_order.rs` |
