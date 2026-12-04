### Fixed

- **Orphan recovery of a directory now lowers its group's used directory
  count.** A directory removed while still open and reclaimed at the next
  mount left its group's `bg_used_dirs_count` one too high, which e2fsck
  reports as "Directories count wrong for group". Recovery now sets the count
  from the directories the group's inode bitmap still holds, so a recovery
  retried after a cut on a volume without a journal ends with the same count
  instead of lowering it twice (#705).
