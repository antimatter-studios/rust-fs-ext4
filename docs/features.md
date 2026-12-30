# Features

What this driver does today, what it refuses, and what is coming. **Every
pull request that adds, fixes, refuses or removes behaviour adds its row to
[`features.d/`](../features.d/README.md), in the same pull request**, and the
next release writes it here (AGENTS.md). The reasoning behind each change
is in [CHANGELOG.md](../CHANGELOG.md); the feature-bit decisions are in
[format-conformance-gaps.md](format-conformance-gaps.md) and the write plan in
[ext4-full-write-support.md](ext4-full-write-support.md).

**Since** is the release a row's current state shipped in, with the issue or
pull request that landed it where the history names one. Work merged after
the last release is **Unreleased (#N)** in its `features.d/` fragment until
the next one. **Tracking** names the open issue, or the write-plan item, for
anything not finished.

States:

- **Supported**: works, and is checked against e2fsprogs, the Linux kernel or
  lwext4 in the harness VM.
- **Experimental**: works in every test, but is new.
- **Partial**: works for part of the case, and the row says which part.
- **Refused**: recognised and refused by name, rather than misread.
- **Not supported**: neither read nor refused by name.
- **Upcoming**: an open issue with a plan.

## Reading

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| ext2, ext3 and ext4 volumes; 1, 2 and 4 KiB blocks | Supported | 0.1.0 | | `end_to_end.rs`, `ext2_basic.rs`, `oracle_debugfs.rs` |
| Inodes with extra fields; `stat`, `readdir`, `readlink`, `read` | Supported | 0.1.0 | | `inode_basic.rs`, `readlink_oracle.rs`, `kernel_readback_capi.rs` |
| Extent trees, any depth; uninitialised extents read as zeros | Supported | 0.1.0 | | `capi_deep_extents.rs`, `leading_hole_deep_tree.rs` |
| Indirect block maps: direct, single, double, triple | Supported | 0.1.0 | | `ext2_basic.rs` |
| HTree directories: legacy, `half_md4`, `tea` hashes | Supported | 0.1.0 | | `htree_lookup.rs`, `htree_index_descent_oracle.rs`, `htree_hash_differential.rs` |
| Large directories (`large_dir`) | Supported | 0.1.0 | | `largedir.rs`, `largedir_basic.rs` |
| Inline-data files, including the `system.data` spill | Supported | 0.1.0; spill checked 0.5.0 | | `capi_inline_data.rs`, `inline_data_basic.rs` |
| Inline-data directories | Partial: entries that spilled into `system.data` are not found | 0.6.0 | format-conformance-gaps.md G3 | `inline_dir_kernel_reads.rs` |
| Extended attributes: in-inode, external block, shared external blocks, EA inodes | Supported | 0.1.0; shared 0.6.0 (#246) | | `xattr_basic.rs`, `xattr_external_block.rs`, `shared_xattr_block.rs` |
| POSIX ACLs (`system.posix_acl_*`) | Supported | 0.1.0 | | `acl_basic.rs`, `kernel_readback.rs` |
| `metadata_csum`, `csum_seed`, `gdt_csum` verified on every checksummed block | Supported | 0.1.0 | | `checksum_corruption.rs`, `repro_csum_seed_op_coverage.rs` |
| `meta_bg` group descriptors | Supported | 0.6.0 (#235) | | `meta_bg_oracle.rs` |
| `sparse_super2` backup superblocks | Supported | 0.6.0 | | `sparse_super2_backup_bgs_oracle.rs` |
| 32-byte descriptors on non-64bit volumes | Supported | 0.6.0 | | `non_64bit_desc_size.rs` |
| Timestamps past 2038, epoch-extension bits | Supported | 0.5.0; automatic times 0.6.0 (#324) | | `timestamps_past_2038_oracle.rs` |
| JBD2 replay on a writable mount: descriptor, commit and revoke blocks, v2 and v3 checksums; the superblock's free block and inode counts recounted from the group descriptors when recovery completes | Supported | 0.1.0; checksums 0.6.0 (#229); recount 0.10.0 (#507) | | `journal_replay.rs`, `jbd2_checksums_oracle.rs`, `journal_mount_recovery.rs`, `lazy_write_over_kernel_log.rs` |
| Replay into memory on a read-only mount, the device untouched | Supported | 0.6.0 (#234) | | `ro_mount_replays_in_memory.rs` |
| Lazy replay (`mount_rw_with_callbacks_lazy`); writes refused until the log is replayed | Supported | 0.1.4; refusal 0.6.0 (#409) | | `capi_lazy_replay.rs`, `lazy_replay_reloads_state.rs`, `lazy_write_over_kernel_log.rs` |
| Orphan list read and replayed | Supported | 0.1.4; free counts after a cut recovery 0.10.0 (#696); used directory count after an orphaned directory 0.10.0 (#705); `i_blocks` after a cut truncate recovery 0.10.0 (#715) | | `orphan_list_basic.rs`, `orphan_recovery.rs`, `fs.rs` `unjournaled_orphan_recovery_survives_a_cut_after_every_write`, `recovery_of_an_orphaned_directory_leaves_the_used_directory_count_right_after_every_cut`, `unjournaled_recovery_of_a_truncate_orphan_keeps_i_blocks_over_every_cut` |
| Names that are not UTF-8 | Supported | 0.6.0 (#420) | | `non_utf8_names_oracle.rs`, `capi_non_utf8_path.rs` |
| `bigalloc` volumes | Supported, read-only | 0.6.0 (#237) | | `bigalloc_read_oracle.rs` |
| `encrypt` volumes: plain files read, encrypted inodes refused by name | Partial | 0.6.0 (#236) | | `encrypt_per_inode.rs` |
| Casefolded directories | Partial: names found by a linear scan; case-insensitive lookup does not work | 0.3.0 | write plan 9.3 | |
| `mmp` volumes | Supported, read-only | 0.5.0 | format-conformance-gaps.md G4 | `feature_matrix.rs` |
| An unknown incompatible feature bit | Refused | 0.1.0 | | `src/features.rs` unit tests |
| A hostile or truncated superblock, inode or descriptor | Refused | 0.5.1 | | `hostile_superblock.rs`, `bgd_pointer_bounds.rs` |
| Fuzzed decoders | Supported | 0.6.0 (#281) | | `fuzz_decoders.rs`, `fuzz_smoke.rs` |
| fs-verity, fscrypt contents | Not supported | | write plan 9.6, 9.7 | |
| Third-implementation cross-check against lwext4 | Supported | 0.6.0 | | `lwext4_cross_validate.rs` |
| Listing block-mapped (ext2, ext3) directories | Supported | 0.10.0 (#650) | | `read_dir_block_mapped.rs` |
| Path lookup through symbolic links, including a final directory link followed by a slash; an unsuffixed final link keeps its own identity | Supported | 0.10.0 (#559) | | `cli_path_symlink_kernel.rs`, `inode_api.rs` |
| Fast symlinks owning xattr blocks: verify and unlink keep the target inline | Supported | 0.11.0 (#809) | #808 | `src/fs.rs` `verify_accepts_a_fast_symlink_with_an_external_xattr_block`, `unlinking_a_fast_symlink_with_ea_inode_charge_frees_no_block_named_by_its_target` |
| Verify claims each inode's external xattr block | Supported | 0.11.0 (#810) | #810 | `src/fs.rs` `verify_claims_a_regular_files_external_xattr_block`, `verify_claims_a_fast_symlinks_external_xattr_block`, `verify_claims_an_ea_inodes_external_xattr_block` |
| `..` lookup in an indexed directory whose root keeps an old directory-block tail | Supported | 0.11.0 (#804) | | `src/path.rs`, `htree_root_with_kernel_tail_bytes.rs` |
| An EA-inode xattr value larger than 64 KiB or the volume | Refused | 0.11.0 (#806) | #807 | `src/ea_inode.rs` `bounded_value` |

## Checking

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| `fsck.ext4` / `Filesystem::audit`: link counts, dangling entries, directory-block checksums, uninitialised groups, wrong `..`; fsck(8) exit status | Supported, a subset of e2fsck | 0.1.4; tool 0.6.0 (#446) | | `fsck_audit.rs`, `cli_fsck.rs`, `cli_fsck_oracle.rs`, `fsck_dir_block_checksum_oracle.rs` |
| A directory the audit cannot read reported as a finding | Supported | 0.7.0 (#445) | | `fsck_unreadable_dir.rs`, `fsck_unreadable_dir_oracle.rs` |
| Repair (`-y`): duplicate directory entries, link-count drift | Partial: those two findings only | 0.1.4 | write plan 6.4 | `fsck_repair.rs` |
| Bitmap-against-tree verifier (`verify::verify`) | Supported | 0.1.4 | | `verify_basic.rs` |
| Auditing a `bigalloc` volume | Refused by name | 0.6.0 (#237) | | `bigalloc_read_oracle.rs` |
| Journal copies for recovery (`scan_journal`): every block the journal ring still holds, checkpointed transactions included, with commit and checksum state | Experimental | 0.10.0 (#649) | | `salvage_journal_oracle.rs`, `salvage::journal` unit tests |
| Damage-tolerant block maps and directory scans for recovery (`fs_ext4::salvage`): extent trees and indirect blocks followed past faults, directories read past broken records, deleted entries from the slack | Experimental | 0.10.0 (#647) | | `salvage_maps_oracle.rs`, `salvage::maps` and `salvage::dirs` unit tests |
| Damage-tolerant reads for recovery (`fs_ext4::salvage`): every superblock copy, every copy of the group descriptor tables and inodes, each with its checksum verdict, and a damage report; geometry from a backup when the primary is unusable | Experimental | 0.10.0 (#646) | | `salvage_structures_oracle.rs`, `salvage::structures` unit tests |
| Salvage verbs for recovery (`Ext4Salvage`): find candidates, walk extents, rebuild the tree, report damage, read by extent, materialize from a plan | Experimental | 0.10.0 (#648) | | `salvage_verbs_oracle.rs`, `salvage::verbs` unit tests |
| An inode's `i_blocks` checked against the data, tree and xattr blocks it holds, and the EA-inode values it owns | Supported, reported and not repaired | 0.10.0 (#715) | #709 | `fs.rs` `the_audit_reports_an_i_blocks_that_is_not_what_the_inode_holds`, `the_audit_counts_an_ea_inode_value_in_its_owners_i_blocks` |

## Writing

Every multi-block operation commits through the JBD2 writer with four fences,
and a crash at any write leaves the volume either before or after the
operation. Writes are checked by `e2fsck -fn`, `debugfs` and the Linux kernel
reading the result back in the guest.

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| `create`, `unlink`, `mkdir`, `rmdir` | Supported | 0.1.0 | | `capi_create.rs`, `capi_unlink.rs`, `capi_mkdir_rmdir.rs`, `journal_writer_crash_dir_ops.rs` |
| `link`, `symlink` (fast and slow) | Supported | 0.1.0 | | `capi_link.rs`, `capi_symlink.rs`, `capi_long_symlink.rs` |
| `rename`: POSIX no-clobber and overwrite, cross-directory `..` | Supported | 0.1.0 | | `capi_rename_semantics.rs`, `capi_rename_overwrite.rs`, `journal_writer_crash_rename_write.rs` |
| `chmod`, `chown`, `utimens`, `set_flags` | Supported | 0.1.0; `set_flags` 0.3.0, kernel-checked 0.6.0 | | `capi_chmod_chown.rs`, `capi_utimens.rs`, `set_flags_oracle.rs` |
| `mknod` | Supported | 0.3.0 | | `capi_ino_api.rs`, `rename_file_type_oracle.rs` |
| Positional write (`pwrite`), allocating | Supported | 0.2.0 | | `capi_pwrite.rs`, `pwrite_chunking_oracle.rs`, `pwrite_enospc_oracle.rs` |
| Whole-file replace | Supported | 0.1.0 | | `capi_write_file.rs`, `capi_write_file_allocates_blocks.rs` |
| Truncate, shrink and grow (sparse), bounded by the inode's mapping format | Supported | 0.1.0 | | `capi_truncate.rs`, `capi_truncate_grow.rs`, `sparse_grow.rs`, `journal_writer_truncate_shrink.rs`, `cli_truncate_kernel.rs` |
| Truncate of a file mapped by indirect blocks (ext2/ext3) | Refused | 0.6.0 | | |
| Extent trees: promotion and inserts at any depth | Supported | 0.1.4 | | `extent_deep_insert.rs`, `extent_multi_level.rs`, `truncate_multilevel.rs` |
| `fallocate`: `KEEP_SIZE`, `PUNCH_HOLE`, `ZERO_RANGE`, unaligned ranges | Supported | 0.1.4 | | `fallocate_keep_size.rs`, `fallocate_punch_zero.rs`, `punch_unaligned_oracle.rs`, `fallocate_crash_safety.rs` |
| Extended attributes: in-inode and external block, set and remove | Supported | 0.1.0; in-inode `ext_attr` 0.10.0 (#596) | | `capi_setxattr.rs`, `capi_removexattr.rs`, `xattr_one_copy_oracle.rs`, `xattr_in_inode_ext_attr_oracle.rs` |
| External xattr blocks shared between inodes (EA refcount) | Not supported: a write never shares one | | write plan 3.5 | |
| Inline-data files: write, replace and truncate, converting to extents | Supported | 0.6.0 (#415) | | `inline_file_writes_oracle.rs`, `kernel_inline_writes.rs` |
| Inline-data directories: entries added and removed, converting to a block | Supported | 0.6.0 (#414) | | `inline_dir_writes_oracle.rs` |
| HTree directories: inserts and leaf splits in one transaction | Supported | 0.6.0 (#302, #347) | | `htree_dir_writes_oracle.rs`, `htree_split_write_cut.rs` |
| HTree interior index node split | Partial: a full interior node is refused | | | |
| ext2 and ext3 writes (indirect block maps) | Supported | 0.4.0 (#22) | | `mkfs_ext3_oracle.rs`, `ext2_basic.rs` |
| An ext2/ext3 directory that needs the double-indirect block | Refused | 0.6.0 | | `src/fs.rs` unit tests |
| Multiple block groups, uninitialised groups | Supported | 0.4.0; uninit groups 0.4.1, 0.6.0 | | `allocations_into_an_uninit_group.rs`, `uninit_group_flags_cleared.rs`, `lazy_write_over_kernel_log.rs` |
| A volume with a read-only-compatible bit the writer does not maintain (quota, project, orphan file, bigalloc) | Refused for writing | 0.6.0 (#77) | write plan 9.4, 9.5 | `ro_compat_write_guard.rs` |
| Writing an `mmp`, `casefold` or `encrypt` volume | Refused | 0.6.0 (#76) | | `feature_matrix.rs` (mmp), `encrypt_per_inode.rs` |
| JBD2 journal modes other than ordered | Not supported | | write plan 5.3 | |
| Orphan-list insert on an unlink of an open file | Not supported | | write plan 6.3 | |
| Volume label, set after the volume is made | Supported | 0.7.0 (#447) | | `volume_label.rs`, `volume_label_oracle.rs`, `capi_set_volume_label.rs` |
| Resize | Not supported (`not implemented`, exit 3) | 0.6.0 | | `cli_fs_images.rs` |
| A change that is refused leaves the volume byte for byte as it was, and none frees or writes system blocks, trusts a bitmap or extent node that fails its checksum, or gives out an inode in use | Supported | 0.10.0 (#694) | | `fs::refused_changes`, `cli_fs_write.rs` |
| Without a journal: a commit's new blocks are written and flushed before the blocks that point at them, so a cut leaves no pointer to an unwritten extent block | Supported | 0.10.0 (#702) | #695 | `src/fs/no_journal_write_order.rs` |
| Without a journal: extent-tree splits during file writes, fallocate, and directory growth preserve the old or new mapping after a cut | Supported | 0.10.0 (#707) | #704 | `src/fs/no_journal_write_order.rs` |
| Without a journal: a punch copies only the changed path of the extent tree to new blocks, so a one-block punch needs as many free blocks as the tree is deep, and every cut leaves the old or the new file | Supported | 0.10.0 (#728) | #718 | `src/fs/no_journal_write_order.rs` |
| Activation of `large_file` when a regular file grows beyond 2 GiB - 1 | Supported: the flag and inode commit together, including concurrent creates on one mount | 0.10.0 (#610) | #606 | `fs::concurrent_writers::concurrent_large_file_activation_without_journal`, `fs::concurrent_writers::concurrent_large_file_activation_with_journal`, `fs::concurrent_writers::needs_host::concurrent_large_file_activation_is_clean_to_e2fsck` |

## Making a filesystem

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| `mkfs.ext4` / `fs_ext4_mkfs`: ext2, ext3 and ext4, multiple groups, `/lost+found` | Supported | 0.4.0 (#22); `/lost+found` 0.7.0 (#443) | | `mkfs_e2fsck_oracle.rs`, `mkfs_ext3_oracle.rs`, `mkfs_lost_found_oracle.rs`, `cli_mkfs_oracle.rs` |
| 16 KiB blocks and larger | Supported | 0.6.0 | | |
| Inode count from a bytes-per-inode ratio, by default by volume size as `mke2fs` chooses it (`FormatOptions::bytes_per_inode`, `mkfs.ext4 -i` / `--bytes-per-inode`) | Supported | 0.10.0 (#608) | | `mkfs_default_inode_count.rs`, `mkfs_bytes_per_inode.rs`, `mkfs_default_inode_count_oracle.rs`, `cli_mkfs.rs` |
| Inode count chosen at format time (`FormatOptions::inodes_count`, `mkfs.ext4 -N` / `--inodes`), rounded as `mke2fs -N` rounds it | Supported | 0.10.0 (#605) | | `mkfs_inode_count.rs`, `mkfs_inode_count_oracle.rs`, `cli_mkfs.rs` |
| `large_file` set on every volume formatted, as `mke2fs` sets it | Supported | 0.10.0 (#605) | | `large_file_feature.rs`, `large_file_oracle.rs` |
| A short last block group left off the volume when it cannot hold its metadata and 50 data blocks, as `mke2fs` does | Supported | 0.10.0 (#607) | | `mkfs_short_last_group.rs`, `mkfs_short_last_group_oracle.rs` |

## Interfaces

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| C ABI: every mount, read and write entry point above, by path or by inode | Supported | 0.1.0; inode-addressed 0.6.0 (#419) | | `capi_basic.rs`, `inode_api.rs`, `capi_header_names_real_functions.rs`, `kernel_readback_capi.rs` |
| `fs_core` device mount | Supported | 0.6.0 (#365) | | `capi_fs_core_mount.rs` |
| `fs_ext4_flush`, `fs_ext4_fresh_read` | Supported | 0.6.0 (#405) | | `capi_flush.rs` |
| Paths as bytes, not UTF-8 | Supported | 0.6.0 | | `capi_non_utf8_path.rs`, `capi_paths.rs` |
| Concurrent callers | Supported: concurrent reads and serialized high-level writes on one journaled or journal-less mount; reads are not transaction snapshots; unmount and mutable mount controls require exclusive access | 0.10.0 (#610) | #606 | `capi_concurrency.rs`, `fs::concurrent_writers`, `capi::concurrent_writers`, `fs::write_serialization`, `write_lock_contract.rs` |
| `wasm32-unknown-unknown` build, run under Node | Supported | 0.6.0 (#312) | | `wasm.rs` |
| `fs.ext4` `ls`, `read`, `write`, `mkdir`, `get`/`info`, `set label` (`--features cli`) | Supported | 0.6.0 (#444, #448); label 0.7.0 (#447) | | `cli_fs_images.rs`, `cli_fs_write.rs`, `cli_fs_write_oracle.rs`, `cli_fs_kernel.rs` |
| `rust-fs-ext4 doctor`, man pages, shell completions | Supported | 0.6.0 | | `cli_dispatch.rs`, `cli_docs.rs`, `one_binary_on_path.rs` |
| `fs.ext4 ls`: shared recursive-listing arguments, help, defaults and bound-reached errors (`--features cli`) | Supported | 0.10.0 (#615) | antimatter-studios/rust-fs-core#406 | `cli_ls_recursive_kernel.rs`, `tests/cli/test-ls-recursive.sh` |
| `fs.ext4 export --recursive` and `import --recursive`: a tree that published some items and left others out exits 5; one that published nothing exits 1 (`--features cli`) | Supported | 0.10.0 (#615) | antimatter-studios/rust-fs-core#361 | `cli_export_tree_kernel.rs`, `cli_import_tree_kernel.rs` |
| `fs.ext4 write --atomic PATH`: crash-atomic publication with metadata preservation | Supported on journaled ext4 for extent-mapped regular files with one name | 0.10.0 | #699 | `cli_write_atomic.rs`, `cli_write_atomic_oracle.rs` |
| `fs.ext4 export PATH DEST [--replace]`: bounded single-file export with a SHA-256 report, complete-file publication and raw stdout (`--features cli`) | Supported | 0.10.0 (#547) | | `cli_export_kernel.rs` |
| `fs.ext4 export --recursive PATH DEST`: shared directory-tree export with a per-item report, existing-file refusal and `--max-depth` | Supported | 0.10.0 (#573) | | `cli_export_tree_kernel.rs` |
| `fs.ext4 export --recursive --preserve=links,times`: hard links, symlink targets and inode times | Supported | 0.10.0 (#574) | | `cli_export_tree_kernel.rs` |
| `fs.ext4 import SRC PATH [--replace] [--verify]`: bounded single-file import, complete-file journaled publication and fresh staged readback (`--features cli`) | Supported | 0.10.0 | | `cli_import_kernel.rs`; requires a journal; stdin spools to disk |
| `fs.ext4 import --recursive`: shared directory-tree import | Unsupported | | #550 | BLOCKED: needs rust-fs-core tree source traits released |
| `fs.ext4 ln`: a hard link through the library's link, or with `-s` a fast or slow symbolic link through its symlink, refusals decided read-only for the reasons the kernel gives `linkat` and `symlinkat` (`--features cli`) | Supported | 0.10.0 (#518) | | `cli_ln_kernel.rs`, `tests/cli/test-ln.sh` |
| `fs.ext4 ls --recursive`: depth-first paths with names sorted as bytes, finite depth and entry bounds, symlinks never followed, revisited directories not re-entered, and the partial report kept on failure (`--features cli`) | Supported | 0.10.0 (#515) | | `cli_ls_recursive_kernel.rs`, `tests/cli/test-ls-recursive.sh` |
| `fs.ext4 mkdir --parents`: every missing directory on the way made through the library's mkdir in one writable open, a chain already there left unwritten, refusals decided read-only for the reasons the kernel's `mkdir -p` gives (`--features cli`) | Supported | 0.10.0 (#519) | | `cli_mkdir_kernel.rs`, `tests/cli/test-write.sh` |
| `fs.ext4 mv`: a name moved or renamed through the library's rename, replacing only with `--replace`, refusals decided read-only for the reasons the kernel gives `renameat2` (`--features cli`) | Supported | 0.10.0 (#517) | | `cli_mv_kernel.rs`, `tests/cli/test-mv.sh` |
| `fs.ext4 rm` and `rmdir`: a name or an empty directory removed through the library's unlink and rmdir, refusals decided read-only for the reasons the kernel gives (`--features cli`) | Supported | 0.10.0 (#516) | | `cli_rm_kernel.rs`, `tests/cli/test-rm.sh` |
| `fs.ext4 stat`: one path's inode, type, mode, owner, links, size, allocated bytes, device numbers and all four times to the nanosecond, null where the inode has no room (`--features cli`) | Supported | 0.10.0 (#514) | | `cli_stat_kernel.rs`, `tests/cli/test-stat.sh` |
| rust-fs-core three layers (`fs_ext4::layers`): `VolumeAPI`, `OpenVolume`, `PrimitiveAPI` with `SalvageAdapter`, `FileAPI` | Experimental | 0.10.0 (#651) | #644 | `layers_conformance.rs`, `layers_fixtures.rs`, `layers_oracle.rs` |
| `fs.ext4 truncate`: a regular file's length set through the library's truncate, a shrink releasing the blocks past the new end and a grow reading back zeros, refusals decided read-only for the reasons the kernel's `truncate` gives, the shrink of a block-mapped file and an encrypted file answering exit 3 (`--features cli`) | Supported | 0.10.0 (#520) | | `cli_truncate_kernel.rs`, `tests/cli/test-write.sh` |
| `fs.ext4 write --at`: stdin written into a regular file at a position through the library's positional write, nothing truncated and a gap past the end reading back zeros, refusals decided read-only for the reasons the kernel's `dd conv=notrunc` gives, a block-mapped or encrypted file answering exit 3 (`--features cli`) | Supported | 0.10.0 (#521) | | `cli_pwrite_kernel.rs`, `tests/cli/test-write.sh` |
| `fs.ext4 xattr PATH [NAME]`: a path's extended attributes listed as JSON or text names and sizes, or one value written as raw bytes to stdout or `-o FILE`, from the inode, an external block or an EA inode, a symlink's own and never its target's; a name that is not UTF-8 listed lossily with its bytes in `name_hex` and read by the raw bytes of NAME (`--features cli`) | Supported | 0.10.0 (#522, #541) | | `cli_xattr_kernel.rs`, `tests/cli/test-stat.sh` |
| `fs.ext4` reading verbs (`ls`, `ls -R`, `stat`, `read`, `export`) report a missing path as the `not_found` error kind, exit 1 (`--features cli`) | Supported | 0.10.0 (#595) | | `cli_fs_images.rs`, `cli_export_kernel.rs`, `tests/cli/test-fs.sh`, `tests/cli/test-stat.sh`, `tests/cli/test-ls-recursive.sh` |
| `fs.ext4` namespace verbs (`rm`, `rmdir`, `mv`, `ln`, `mkdir`, `truncate`, `write --at`) exit 4 when the volume's state refuses them: not empty, already exists, missing target, not a directory (`--features cli`) | Supported | 0.10.0 (#592) | | `cli_rm_kernel.rs`, `cli_mv_kernel.rs`, `cli_ln_kernel.rs`, `cli_mkdir_kernel.rs`, `cli_truncate_kernel.rs`, `cli_pwrite_kernel.rs`, `cli_fs_write.rs`, `tests/cli/test-rm.sh` |
| C ABI behind the `ffi` feature | Experimental; `capi` and rust-fs-core's `ffi` module beneath it compile only with `features = ["ffi"]`, so a Rust crate depending on this one links no second copy of core's `fs_core_*` symbols; a C consumer asks for `ffi`, and `chore staticlib` builds every function the headers declare | 0.10.0 (#641) | #641 | `tests/ffi_is_opt_in.rs`, `chore check:c-abi-symbols` |
| Fresh Cargo builds with the `fs_core` C ABI | Supported | 0.10.0 (#773) | | `tests/scripts/test-core-ffi-version.sh` |
| `chore staticlib` with cargo's target directory moved | Supported | 0.10.0 (#625) | | `test-staticlib-target-dir.sh` |
| `fs.ext4 export --recursive`: an unreadable regular file is reported as failed without a destination, remaining files retain their kernel digests, and a partial tree exits nonzero | Supported | 0.10.0 (#571) | | `cli_export_tree_kernel.rs` |
| An ext4 image opened from a borrowed `&[u8]` without copying it: `SliceDevice<'a>`, `BorrowedFilesystem<'a>` (`open_slice`/`mount_slice`) and `BorrowedExt4Volume<'a>` (`open_slice`/`mount_slice`) | Supported | 0.11.0 (#798) | | `open_from_slice.rs` |
