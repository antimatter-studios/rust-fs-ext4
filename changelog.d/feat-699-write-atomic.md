### Added

- `fs.ext4 write --atomic` publishes a complete file in one journal transaction, retaining the existing file's permissions, ownership, and extended attributes. It refuses replacements the journal cannot publish in one step.
