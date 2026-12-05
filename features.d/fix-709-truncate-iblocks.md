## Checking

| An inode's `i_blocks` checked against the data, tree and xattr blocks it holds, and the EA-inode values it owns | Supported, reported and not repaired | Unreleased (#715) | #709 | `fs.rs` `the_audit_reports_an_i_blocks_that_is_not_what_the_inode_holds`, `the_audit_counts_an_ea_inode_value_in_its_owners_i_blocks` |
