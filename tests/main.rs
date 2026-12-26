//! Native integration tests share a single libtest harness.

#![cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]

mod cli_support;
mod direct_commit;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod disk_wait;
mod image_device;
mod sparse_device;
#[cfg(feature = "ffi")]
mod strict_sector;
mod unreadable_dir;

#[path = "."]
mod suites {
    mod acl_basic;
    #[cfg(feature = "ffi")]
    mod all_images_rw_smoke;
    mod alloc_counter_consistency;
    mod allocations_into_an_uninit_group;
    mod bgd_pointer_bounds;
    mod bigalloc_read_oracle;
    mod block_cache_integration;
    mod block_mapped_writes_on_csum;
    #[cfg(feature = "ffi")]
    mod capi_acl_xattrs;
    #[cfg(feature = "ffi")]
    mod capi_basic;
    #[cfg(feature = "ffi")]
    #[cfg(feature = "ffi")]
    mod capi_callback_alignment;
    #[cfg(feature = "ffi")]
    mod capi_callback_alignment_oracle;
    #[cfg(feature = "ffi")]
    mod capi_callback_rw;
    #[cfg(feature = "ffi")]
    mod capi_chmod_chown;
    #[cfg(feature = "ffi")]
    mod capi_concurrency;
    #[cfg(feature = "ffi")]
    mod capi_create;
    #[cfg(feature = "ffi")]
    mod capi_create_mkdir_rmdir_errno;
    #[cfg(feature = "ffi")]
    mod capi_csum_variants;
    #[cfg(feature = "ffi")]
    mod capi_deep_extents;
    #[cfg(feature = "ffi")]
    mod capi_errno;
    #[cfg(feature = "ffi")]
    mod capi_flush;
    #[cfg(feature = "ffi")]
    mod capi_fs_core_mount;
    mod capi_header_names_real_functions;
    #[cfg(feature = "ffi")]
    mod capi_htree;
    #[cfg(feature = "ffi")]
    mod capi_inline_data;
    #[cfg(feature = "ffi")]
    mod capi_ino_api;
    #[cfg(feature = "ffi")]
    mod capi_input_validation;
    #[cfg(feature = "ffi")]
    mod capi_largedir;
    #[cfg(feature = "ffi")]
    mod capi_lazy_replay;
    #[cfg(feature = "ffi")]
    mod capi_link;
    #[cfg(feature = "ffi")]
    mod capi_link_errno;
    #[cfg(feature = "ffi")]
    mod capi_long_symlink;
    #[cfg(feature = "ffi")]
    mod capi_manyfiles;
    #[cfg(feature = "ffi")]
    mod capi_mkdir_rmdir;
    #[cfg(feature = "ffi")]
    mod capi_mkdir_rmdir_cycle;
    #[cfg(feature = "ffi")]
    mod capi_name_too_long;
    #[cfg(feature = "ffi")]
    mod capi_non_utf8_path;
    #[cfg(feature = "ffi")]
    mod capi_paths;
    #[cfg(feature = "ffi")]
    mod capi_pwrite;
    #[cfg(feature = "ffi")]
    mod capi_readlink_basic;
    #[cfg(feature = "ffi")]
    mod capi_removexattr;
    #[cfg(feature = "ffi")]
    mod capi_rename;
    #[cfg(feature = "ffi")]
    mod capi_rename_overwrite;
    #[cfg(feature = "ffi")]
    mod capi_rename_semantics;
    #[cfg(feature = "ffi")]
    mod capi_resilience;
    #[cfg(feature = "ffi")]
    mod capi_set_volume_label;
    #[cfg(feature = "ffi")]
    mod capi_setxattr;
    #[cfg(feature = "ffi")]
    mod capi_symlink;
    #[cfg(feature = "ffi")]
    mod capi_truncate;
    #[cfg(feature = "ffi")]
    mod capi_truncate_callback_mount;
    #[cfg(feature = "ffi")]
    mod capi_truncate_deep;
    #[cfg(feature = "ffi")]
    mod capi_truncate_frees_blocks;
    #[cfg(feature = "ffi")]
    mod capi_truncate_grow;
    #[cfg(feature = "ffi")]
    mod capi_truncate_type_check;
    #[cfg(feature = "ffi")]
    mod capi_unlink;
    #[cfg(feature = "ffi")]
    mod capi_unlink_errno;
    #[cfg(feature = "ffi")]
    mod capi_utimens;
    #[cfg(feature = "ffi")]
    mod capi_write_file;
    #[cfg(feature = "ffi")]
    mod capi_write_file_allocates_blocks;
    #[cfg(feature = "ffi")]
    mod capi_write_file_csum_integrity;
    #[cfg(feature = "ffi")]
    mod capi_write_file_type_check;
    #[cfg(feature = "ffi")]
    mod capi_write_ops_on_ro_mount;
    #[cfg(feature = "ffi")]
    mod capi_write_path_e2e;
    #[cfg(feature = "ffi")]
    mod capi_xattr;
    #[cfg(feature = "ffi")]
    mod capi_xattr_raw_names_kernel;
    mod checksum_corruption;
    mod ci_plan;
    mod ci_profile;
    mod cli_dispatch;
    mod cli_docs;
    mod cli_export_kernel;
    mod cli_export_tree_kernel;
    mod cli_fs_images;
    mod cli_fs_kernel;
    mod cli_fs_oracle;
    mod cli_fs_write;
    mod cli_fs_write_oracle;
    mod cli_fsck;
    mod cli_fsck_oracle;
    mod cli_import_kernel;
    mod cli_import_preserve_kernel;
    mod cli_import_tree_kernel;
    mod cli_ln_kernel;
    mod cli_ls_recursive_kernel;
    mod cli_mkdir_kernel;
    mod cli_mkfs;
    mod cli_mkfs_oracle;
    mod cli_mv_kernel;
    mod cli_path_symlink_kernel;
    mod cli_pwrite_kernel;
    mod cli_rm_kernel;
    mod cli_stat_kernel;
    mod cli_transfer_xattrs_kernel;
    mod cli_truncate_kernel;
    mod cli_write_atomic;
    mod cli_write_atomic_oracle;
    mod cli_xattr_kernel;
    mod commit_cache_bounded;
    mod deep_dir_extent_nodes_are_distinct;
    mod descriptor_pointers_and_csum_v2_tags;
    mod dir_block_checksums_after_writes;
    mod dir_grow;
    mod dir_nlink_oracle;
    mod direct_commit_failure;
    mod direct_commit_failure_oracle;
    #[cfg(feature = "ffi")]
    mod encrypt_per_inode;
    mod end_to_end;
    mod ext2_basic;
    mod extent_block_checksum;
    mod extent_block_checksum_kernel;
    mod extent_block_checksum_oracle;
    mod extent_block_leaks;
    mod extent_deep_insert;
    mod extent_merge_length_limit;
    mod extent_multi_level;
    mod extent_old_place;
    mod fallocate_crash_safety;
    mod fallocate_keep_size;
    mod fallocate_past_four_extents;
    mod fallocate_punch_zero;
    mod feature_matrix;
    mod ffi_is_opt_in;
    mod fsck_audit;
    mod fsck_bogus_entry_hardlinks;
    mod fsck_dir_block_checksum;
    mod fsck_dir_block_checksum_oracle;
    mod fsck_repair;
    mod fsck_uninit_groups_oracle;
    mod fsck_unreadable_dir;
    mod fsck_unreadable_dir_oracle;
    mod fsck_wrong_dotdot;
    mod fuzz_write_paths;
    mod gdt_csum_writes;
    mod group_layout_oracle;
    mod guest_scratch_contract;
    mod hostile_superblock;
    mod htree_dir_writes_oracle;
    mod htree_hash_differential;
    mod htree_hash_vectors;
    mod htree_index_descent_oracle;
    mod htree_lookup;
    mod htree_root_with_kernel_tail_bytes;
    mod htree_split_write_cut;
    mod inline_data_basic;
    #[cfg(feature = "ffi")]
    mod inline_dir_kernel_reads;
    mod inline_dir_writes_oracle;
    mod inline_file_writes;
    mod inline_file_writes_oracle;
    mod inode_api;
    mod inode_api_e2fsck;
    mod inode_basic;
    mod jbd2_basic;
    mod jbd2_checksums_oracle;
    mod jbd2_layouts_oracle;
    mod journal_escape_oracle;
    mod journal_maxlen_bound;
    mod journal_mount_recovery;
    mod journal_multi_descriptor_oracle;
    mod journal_replay;
    mod journal_replay_all_or_nothing;
    mod journal_writer_block_zero;
    mod journal_writer_chmod;
    mod journal_writer_crash_dir_ops;
    mod journal_writer_crash_pwrite_rmdir_xattr;
    mod journal_writer_crash_rename_write;
    mod journal_writer_crash_safety;
    mod journal_writer_create_mkdir_link_symlink;
    mod journal_writer_inode_ops;
    mod journal_writer_rename_write_xattr;
    mod journal_writer_truncate_shrink;
    mod journal_writer_unlink_rmdir;
    mod kernel_inline_writes;
    mod kernel_oracle_stopped;
    #[cfg(feature = "ffi")]
    mod kernel_readback;
    #[cfg(feature = "ffi")]
    mod kernel_readback_capi;
    mod kernel_xattr_no_extra_isize;
    mod large_file_feature;
    mod large_file_oracle;
    mod largedir;
    mod largedir_basic;
    mod layers_conformance;
    mod layers_fixtures;
    mod layers_oracle;
    mod layers_stale_dir;
    mod lazy_replay_reloads_state;
    mod lazy_write_over_kernel_log;
    mod leading_hole_deep_tree;
    mod lwext4_cross_validate;
    mod meta_bg_oracle;
    mod mkdir_rmdir;
    mod mkdir_unique_inodes;
    mod mkfs_bin_fsck_oracle;
    mod mkfs_bin_smoke;
    mod mkfs_bytes_per_inode;
    mod mkfs_default_inode_count;
    mod mkfs_default_inode_count_oracle;
    mod mkfs_e2fsck_oracle;
    mod mkfs_ext3_oracle;
    mod mkfs_inode_count;
    mod mkfs_inode_count_oracle;
    mod mkfs_lost_found;
    mod mkfs_lost_found_oracle;
    mod mkfs_roundtrip;
    mod mkfs_short_last_group;
    mod mkfs_short_last_group_oracle;
    mod needs_recovery_oracle;
    mod non_64bit_desc_size;
    #[cfg(feature = "ffi")]
    mod non_utf8_names_oracle;
    mod nul_in_names;
    mod one_binary_on_path;
    mod one_kib_group_count;
    mod open_from_slice;
    #[cfg(feature = "ffi")]
    mod oracle_debugfs;
    mod oracle_encoding;
    mod oracle_verdicts;
    mod oracle_verdicts_live;
    mod orphan_list_basic;
    mod orphan_recovery;
    mod probe_dir_csum_range;
    mod punch_hole_deep_tree;
    mod punch_unaligned_oracle;
    mod pwrite_chunking_oracle;
    mod pwrite_enospc_oracle;
    mod pwrite_fits_the_journal;
    mod pwrite_into_prealloc;
    mod random_operations_e2fsck;
    mod read_dir_block_mapped;
    mod read_link_fast_symlink;
    mod read_path_cost;
    #[cfg(feature = "ffi")]
    mod readlink_oracle;
    mod readme_example;
    mod rename_file_type_oracle;
    mod replace_keeps_xattr_block;
    mod repro_csum_seed_op_coverage;
    mod repro_mkfs_1k_op_coverage;
    mod repro_no_csum_op_coverage;
    mod repro_wants_dir_symlinks;
    mod reserved_inodes_past_group_0_oracle;
    mod ro_compat_write_guard;
    mod ro_mount_replays_in_memory;
    mod runtime_provider;
    mod salvage_journal_oracle;
    mod salvage_maps_oracle;
    mod salvage_structures_oracle;
    mod salvage_verbs_oracle;
    mod set_flags_oracle;
    mod shared_xattr_block;
    mod sparse_grow;
    mod sparse_super2_backup_bgs_oracle;
    mod superblock_basic;
    mod symlink_target_kernel;
    mod test_contract;
    mod test_image_io;
    mod test_temp_policy;
    mod timestamps_past_2038_oracle;
    mod truncate_basic;
    mod truncate_multilevel;
    mod truncate_refuses_non_files;
    mod uninit_group_backup_superblock;
    mod uninit_group_flags_cleared;
    mod utimens_nsec_range;
    mod verify_basic;
    mod volume_label;
    #[cfg(feature = "ffi")]
    mod volume_label_oracle;
    mod write_lock_contract;
    mod writes_verify_the_block_they_restamp;
    mod xattr_basic;
    mod xattr_block_checked_oracle;
    mod xattr_external_block;
    mod xattr_in_inode_ext_attr_oracle;
    mod xattr_one_copy_oracle;
}
