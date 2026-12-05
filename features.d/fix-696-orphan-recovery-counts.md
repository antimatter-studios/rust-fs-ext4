## Reading

| Orphan list read and replayed | Supported | 0.1.4; free counts after a cut recovery Unreleased (#696); used directory count after an orphaned directory Unreleased (#705); `i_blocks` after a cut truncate recovery Unreleased (#715) | | `orphan_list_basic.rs`, `orphan_recovery.rs`, `fs.rs` `unjournaled_orphan_recovery_survives_a_cut_after_every_write`, `recovery_of_an_orphaned_directory_leaves_the_used_directory_count_right_after_every_cut`, `unjournaled_recovery_of_a_truncate_orphan_keeps_i_blocks_over_every_cut` |
