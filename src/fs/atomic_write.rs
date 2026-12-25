use super::*;
use crate::inode::InodeFlags;

struct ReplacedFile {
    ino: u32,
    inode: Inode,
    raw: Vec<u8>,
    runs: Vec<(u64, u64)>,
}

struct AtomicDestination<'a> {
    dir: InodeRef,
    parent: Inode,
    name: &'a [u8],
    old: Option<ReplacedFile>,
}

impl AtomicDestination<'_> {
    // Use the same buffered namespace edits for the estimate and the commit,
    // so inode-table, bitmap and descriptor blocks are counted once each.
    fn buffer_publication(
        &self,
        fs: &BorrowedFilesystem<'_>,
        stage_ino: u32,
    ) -> Result<BlockBuffer> {
        let mut buf = BlockBuffer::new(fs.sb.block_size());
        fs.buffer_install_rename_destination(
            &mut buf,
            self.dir.ino,
            &self.parent,
            self.name,
            stage_ino,
            crate::dir::DirEntryType::RegFile,
            self.old.is_some(),
        )?;
        if let Some(old) = &self.old {
            fs.buffer_reap_rename_destination(
                &mut buf,
                old.ino,
                &old.inode,
                &mut old.raw.clone(),
                &old.runs,
                true,
            )?;
        }
        let (block, _) = bgd::locate_inode(&fs.sb, &fs.groups, stage_ino)?;
        buf.get_mut(fs, block)?;
        fs.buffer_patch_sb_last_orphan(&mut buf, 0)?;
        Ok(buf)
    }

    fn check_replacement_size(&self, fs: &BorrowedFilesystem<'_>) -> Result<()> {
        if self.old.is_some() {
            let (stage_ino, _) = fs.buffer_new_file_inode(self.dir.ino)?;
            let plan = self.buffer_publication(fs, stage_ino)?;
            fs.require_atomic_publication_capacity(&plan)?;
        }
        Ok(())
    }
}

impl BorrowedFilesystem<'_> {
    /// Stage a new regular inode on the orphan chain, then publish it with
    /// the namespace and reclamation steps of rename in one journal commit.
    /// No intermediate name can survive a crash. A recovering mount reaps
    /// a stage that did not publish.
    ///
    /// The caller must own the writable device exclusively for this mount,
    /// as with other write operations. Retire the mount after an I/O failure.
    #[doc(hidden)]
    pub fn apply_atomic_write(
        &mut self,
        dir: InodeRef,
        name: &[u8],
        data: &[u8],
    ) -> Result<(bool, u64)> {
        self.write_refusal()?;
        if self.journal.is_none() || !self.flavor.uses_extents() {
            return Err(Error::InvalidArgument(
                "atomic write needs an extent-mapped volume with an internal journal",
            ));
        }
        if self.sb.last_orphan != 0 {
            return Err(Error::Corrupt(
                "atomic write requires completed orphan recovery",
            ));
        }
        let dest = self.plan_atomic_destination(dir, name)?;
        dest.check_replacement_size(self)?;

        // Make the unpublished inode recoverable before putting any data
        // in it. The original inode and name remain untouched during staging.
        self.mark_not_clean_once()?;
        let (ino, mut allocation) = self.buffer_new_file_inode(dir.ino)?;
        let mut raw = self.build_regular_file_inode(ino, 0o644)?;
        let generation = Inode::parse(&raw)?.generation;
        raw[0x1a..0x1c].copy_from_slice(&0u16.to_le_bytes());
        self.finalize_inode_raw(ino, generation, &mut raw)?;
        self.buffer_write_inode(&mut allocation, ino, &raw)?;
        self.buffer_patch_sb_last_orphan(&mut allocation, ino)?;
        self.commit_block_buffer(allocation)?;
        self.refresh_metadata()?;

        let stage = InodeRef::new(ino, generation);
        let created = dest.old.is_none();
        let result = (|| {
            let size = self.pwrite_inode(stage, 0, data, true)?;
            let (staged, mut raw) = self.allocated_inode(stage)?;
            let mut publication = dest.buffer_publication(self, ino)?;
            self.require_atomic_publication_capacity(&publication)?;

            if let Some(old) = &dest.old {
                // Carry the inode-local metadata in its existing layout. An
                // external attribute block changes inode pointers in this
                // commit, so its reference count stays put.
                raw.copy_from_slice(&old.raw);
                write_inode_generation(&mut raw, generation);
                Self::patch_inode_block_area(&mut raw, &staged.block)?;
                let flags = old.inode.flags & !InodeFlags::HUGE_FILE.bits();
                raw[0x20..0x24].copy_from_slice(&flags.to_le_bytes());
                let sectors =
                    staged.blocks + Self::xattr_block_sectors(&old.inode, self.sb.block_size());
                Self::patch_inode_size_and_blocks(&mut raw, staged.size, sectors)?;
            }
            raw[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
            raw[0x1a..0x1c].copy_from_slice(&1u16.to_le_bytes());
            write_inode_timestamps(&mut raw, self.runtime.now_unix_seconds());
            self.finalize_inode_raw(ino, generation, &mut raw)?;
            self.buffer_write_inode(&mut publication, ino, &raw)?;
            self.commit_block_buffer(publication)?;
            Ok((created, size))
        })();

        match result {
            Ok(outcome) => {
                self.refresh_metadata()?;
                Ok(outcome)
            }
            Err(error) => {
                // An ordinary error such as ENOSPC has a definite outcome.
                // After a failed device write, the next mount must do the replay.
                if self
                    .journal
                    .as_ref()
                    .is_some_and(|writer| writer.lock().is_ok_and(|writer| writer.is_healthy()))
                    && self.recover_orphans().is_ok()
                {
                    let _ = self.refresh_metadata();
                }
                Err(error)
            }
        }
    }

    /// Plan a replacement on a read-only mount before opening for writing.
    #[doc(hidden)]
    pub fn check_atomic_write_publication(&self, dir: InodeRef, name: &[u8]) -> Result<()> {
        self.plan_atomic_destination(dir, name)?
            .check_replacement_size(self)
    }

    fn plan_atomic_destination<'a>(
        &self,
        dir: InodeRef,
        name: &'a [u8],
    ) -> Result<AtomicDestination<'a>> {
        check_new_entry_name(name)?;
        let (parent, _) = self.live_dir(dir)?;
        let old = match self.find_entry_in_dir(dir.ino, &parent, name) {
            Ok(ino) => {
                let (inode, raw) = self.live_inode(ino.into())?;
                if !inode.is_file()
                    || !inode.has_extents()
                    || inode.links_count != 1
                    || !Self::atomic_write_preserves_flags(&inode)
                {
                    return Err(Error::InvalidArgument(
                        "atomic write needs a mutable extent-mapped regular file with one name",
                    ));
                }
                let runs = self.extent_tree_runs(ino, &inode)?;
                if inode.file_acl != 0 {
                    crate::xattr::check_external_block(
                        &self.csum,
                        inode.file_acl,
                        &self.read_block(inode.file_acl)?,
                    )?;
                }
                Some(ReplacedFile {
                    ino,
                    inode,
                    raw,
                    runs,
                })
            }
            Err(Error::NotFound) => None,
            Err(e) => return Err(e),
        };

        Ok(AtomicDestination {
            dir,
            parent,
            name,
            old,
        })
    }

    fn require_atomic_publication_capacity(&self, plan: &BlockBuffer) -> Result<()> {
        let journal = crate::jbd2::read_superblock(self)?
            .ok_or(Error::Corrupt("atomic write requires an internal journal"))?;
        if journal.block_size != self.sb.block_size() {
            return Err(Error::Corrupt("journal block size differs from the volume"));
        }
        let required = crate::transaction::write_only_block_count(&journal, plan.dirty.len());
        // The journal superblock occupies one of the declared blocks.
        if required >= journal.max_len as usize {
            return Err(Error::Unsupported(
                "the journal is too small to publish the replacement in one transaction",
            ));
        }
        Ok(())
    }

    /// The inode flags we can carry to a fresh inode with different data.
    #[doc(hidden)]
    pub fn atomic_write_preserves_flags(inode: &Inode) -> bool {
        let supported = InodeFlags::EXTENTS
            | InodeFlags::HUGE_FILE
            | InodeFlags::SECRM
            | InodeFlags::UNRM
            | InodeFlags::SYNC
            | InodeFlags::NODUMP
            | InodeFlags::NOATIME;
        inode.flags & !supported.bits() == 0
    }
}
