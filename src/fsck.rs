//! Read-only filesystem audit — a small subset of `ext4 audit tool -n`.
//!
//! Walks the directory tree from inode 2 (root), counting how many
//! directory entries reference each inode. Compares the observed
//! reference count against the inode's stored `i_links_count` and
//! flags mismatches. Also reports directories whose `..` entry does
//! not point at the true parent.
//!
//! Three surfaces:
//! - [`audit`] — synchronous, collects every [`Anomaly`] into a
//!   `Vec` on the returned [`AuditReport`]. Read-only; used by Rust
//!   callers and tests.
//! - [`audit_with_callbacks`] — same read-only walk, but emits
//!   per-phase progress and per-finding events through
//!   caller-supplied closures. Used by the C ABI
//!   (`fs_ext4_fsck_run`) so the host UI can stream progress and
//!   findings live without buffering the full anomaly list for huge
//!   volumes.
//! - [`audit_with_repair`] — same walk + an optional repair pass.
//!   When `repair == true` the function mutates the on-disk image
//!   through the journal writer to fix the subset of anomalies it
//!   knows how to repair (currently: duplicate dirents pointing at
//!   one directory inode, and link-count drift). The C ABI is
//!   intentionally not wired through to this surface yet — the
//!   stable shape of `Anomaly` plus a versioned ABI bump is a
//!   separate task.

use crate::bgd;
use crate::checksum::ExtentTailPlace;
use crate::dir::{self, DirBlockIter, DirEntryType};
use crate::error::{Error, Result};
use crate::features;
use crate::fs::{BlockBuffer, BorrowedFilesystem, Filesystem};
use crate::inode::Inode;
use crate::runtime::Stopwatch;
use crate::superblock::Superblock;
use std::collections::HashMap;
use std::time::Duration;

/// One problem found by [`audit`]. Each variant carries the inode or
/// path needed to act on the finding.
///
/// `#[non_exhaustive]`: the audit learns new findings, and a `match` on
/// this outside the crate needs a `_` arm so a new one does not break it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Anomaly {
    /// A directory entry references an inode whose `i_links_count` is
    /// *less than* the observed reference count. Stored value is too
    /// low — fsck would increase it to `observed`.
    LinkCountTooLow {
        ino: u32,
        stored: u16,
        observed: u32,
    },
    /// Inode's `i_links_count` is *greater than* the observed reference
    /// count. Stored value is too high — fsck would decrease it.
    LinkCountTooHigh {
        ino: u32,
        stored: u16,
        observed: u32,
    },
    /// Dangling directory entry: a dir entry points to an inode with
    /// `i_links_count == 0` or one we couldn't read.
    ///
    /// `observed` is how many dirents reference `child_ino` from the
    /// audit's directory walk. For the readable-but-zero-links case
    /// the rescue path writes `observed` into the inode's
    /// `i_links_count` (it's the same fix as `LinkCountTooLow` from
    /// `stored=0`). For the unreadable case we synthesise
    /// `observed = 0` so the rescue is correctly refused — there's no
    /// safe way to repair an inode we can't read without orphan-list
    /// or `/lost+found` machinery.
    DanglingEntry {
        parent_ino: u32,
        child_ino: u32,
        observed: u32,
    },
    /// A directory's `..` entry does not point at its true parent.
    WrongDotDot {
        dir_ino: u32,
        claims: u32,
        actual_parent: u32,
    },
    /// A directory entry inside `parent_ino` claims its target
    /// (`child_ino`) is a directory, but the target inode's mode bits
    /// are not `S_IFDIR`. Read failures on the child are surfaced as
    /// `DanglingEntry` from the inodes phase instead. Carrying both
    /// inodes lets a repair pass either rewrite the dirent's
    /// `file_type` byte (when the child is a valid non-dir) or
    /// unlink the dirent.
    /// Carries the dirent's `name` so the repair pass can target the
    /// exact record by (parent, name) — necessary when the parent has
    /// multiple hardlinks to the same inode and only one of them has
    /// the wrong `file_type` byte. Stored as raw bytes since ext4
    /// dirent names are not required to be UTF-8.
    BogusEntry {
        parent_ino: u32,
        child_ino: u32,
        name: Vec<u8>,
    },
    /// One block group's free-block / free-inode counters drift from
    /// the bitmap reality. Either the bitmap claims fewer free bits
    /// than the descriptor says (over-count) or more (under-count).
    /// Common after crashes that interrupted bitmap+descriptor pairs
    /// mid-write. Repair walks the bitmap, recomputes the truth, and
    /// patches the descriptor (incl. checksum when metadata_csum is on).
    BlockGroupFreeCountDrift {
        group_index: u32,
        stored_blocks: u32,
        observed_blocks: u32,
        stored_inodes: u32,
        observed_inodes: u32,
    },
    /// Superblock free-block / free-inode totals don't match the sum
    /// across all group descriptors' (post-bitmap) counts. Independent
    /// of `BlockGroupFreeCountDrift`: the per-group descriptors might
    /// agree with their bitmaps but the SB total still disagree (e.g.
    /// a torn write of just the SB block). Repair recomputes from the
    /// bitmaps and writes the SB.
    SuperblockFreeCountDrift {
        stored_blocks: u64,
        observed_blocks: u64,
        stored_inodes: u32,
        observed_inodes: u32,
    },
    /// Multiple directory entries reference the same directory inode.
    /// Illegal — directories can have only one parent dirent (plus . and ..).
    /// Caused by an inode-allocator bug in early `apply_mkdir` (fixed) but
    /// the on-disk wreckage remains until repair runs.
    DuplicateDirentForDirInode {
        ino: u32,
        /// Every (parent_ino, name) tuple that references `ino`.
        /// Sorted: (parent_ino asc, name asc) — repair keeps element 0,
        /// removes the rest.
        dirents: Vec<(u32, String)>,
    },
    /// A directory block's checksum does not match its contents: e2fsck's
    /// "directory passes checks but fails checksum" for a linear block, and
    /// "root node fails checksum" / "internal node fails checksum" when
    /// `htree` is set and the block is an htree index.
    ///
    /// Only reported on `metadata_csum` volumes, and only for a block that
    /// carries a checksum to check. A repair never restamps a block whose
    /// checksum fails unless it is repairing this finding (#344): the
    /// repair pass fixes the checksum of a linear block that passes the
    /// structural checks, as e2fsck does, and leaves an htree index, which
    /// e2fsck rebuilds, reported and untouched.
    DirBlockChecksumMismatch {
        dir_ino: u32,
        logical_block: u64,
        htree: bool,
    },
    /// A directory the walk could not read: its inode does not verify, or
    /// its entries cannot be listed (an extent tree that does not parse, a
    /// block that cannot be read). Nothing beneath it was examined, so the
    /// audit cannot call the volume clean (#445). `reason` is the error the
    /// read failed with.
    ///
    /// Not repairable: e2fsck clears such an inode (`Inode 2 has corrupt
    /// extent header.  Clear inode?`), which loses everything beneath it,
    /// and that is not a decision this repair pass makes.
    UnreadableDirectory { ino: u32, reason: String },
    /// An extent index or leaf block carries its checksum at the block's end, where
    /// releases up to v0.8.0 put it in 2, 8 and 32 KiB blocks, and not after its last
    /// entry slot, where the format puts it. This driver reads such a block, but Linux
    /// refuses it, and with it the file or directory it belongs to.
    ///
    /// Repaired, as e2fsck would recompute the sum: the block's checksum, found at its
    /// end, must hold and its header must be sound, and it is then stamped where the
    /// format puts it. Only on `metadata_csum` volumes.
    ExtentBlockChecksumMisplaced { ino: u32, block: u64 },
    /// An inode's `i_blocks` does not count the blocks it holds: its data blocks, the
    /// index and leaf blocks of its extent tree (or its indirect blocks), its external
    /// xattr block, and the blocks of each xattr value it owns in an EA inode. e2fsck
    /// reports it as "i_blocks is X, should be Y".
    ///
    /// `stored` and `held` are in the inode's own `i_blocks` units: 512-byte sectors, or
    /// filesystem blocks for an inode flagged `HUGE_FILE` on a `huge_file` volume (the
    /// format documentation's `i_blocks_lo` entry). Reported, not repaired.
    BlocksCountWrong { ino: u32, stored: u64, held: u64 },
}

/// Summary returned by [`audit`]. Empty `anomalies` means the subset
/// of invariants checked all held.
#[derive(Debug, Clone, Default)]
pub struct AuditReport {
    /// Every problem found, in no particular order. Populated by the
    /// legacy [`audit`] entry point; left empty by
    /// [`audit_with_callbacks`] (it streams findings through the
    /// caller's closure to avoid buffering on huge volumes).
    pub anomalies: Vec<Anomaly>,
    /// Number of distinct inodes visited via directory entries.
    pub inodes_visited: u32,
    /// Number of directory entries scanned (including `.`, `..`, and tombstones).
    pub entries_scanned: u64,
    /// Number of directories scanned.
    pub directories_scanned: u32,
    /// **Authoritative current count** of anomalies on the
    /// filesystem. After [`audit`] / [`audit_with_callbacks`] this
    /// is the count from the single scan. After a repair pass
    /// (`audit_with_repair` with `repair = true`) this is the
    /// **post-repair re-scan** count — the actual remaining
    /// problems on disk, NOT the pre-repair number minus repaired
    /// (which would be unreliable if our repair logic itself
    /// introduces new anomalies).
    pub anomalies_count: u64,
    /// Number of anomalies the audit ORIGINALLY found, before any
    /// repair commits. Equal to `anomalies_count` for non-repair
    /// runs. After a repair pass: `initial_anomalies_count -
    /// repaired_count` is what we *expect* to remain; the actual
    /// `anomalies_count` from the post-repair re-scan is what
    /// REALLY remains. Discrepancies between the two are how we
    /// notice repair logic has bugs.
    pub initial_anomalies_count: u64,
    /// Anomalies the repair pass actually mutated the disk to fix.
    /// Always zero unless [`audit_with_repair`] ran with `repair = true`.
    /// A repair that failed midway leaves this counter at the number of
    /// successfully-committed fixes — partial progress is intentional
    /// (each commit is its own journal transaction so a crash mid-pass
    /// can't compound the damage).
    pub repaired_count: u64,
}

impl AuditReport {
    pub fn is_clean(&self) -> bool {
        self.anomalies_count == 0
    }
}

/// Phase identifier for [`audit_with_callbacks`] progress callbacks.
///
/// Numeric values match `fs_ext4_fsck_phase_t` in `include/fs_ext4.h`
/// and **must not be reordered** — the C ABI is locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum FsckPhase {
    Superblock = 0,
    Journal = 1,
    Directory = 2,
    Inodes = 3,
    Finalize = 4,
}

impl FsckPhase {
    /// Short ASCII label, mirrored to the C ABI.
    pub fn name(self) -> &'static str {
        match self {
            FsckPhase::Superblock => "superblock",
            FsckPhase::Journal => "journal",
            FsckPhase::Directory => "directory",
            FsckPhase::Inodes => "inodes",
            FsckPhase::Finalize => "finalize",
        }
    }
}

/// Walk the filesystem from `/`, counting directory-entry references
/// to each inode and comparing against each inode's `i_links_count`.
///
/// Capped by `max_dirs_visited` and `max_entries_per_dir` so a
/// deliberately-cyclic or extremely large image can still be audited
/// in bounded time. For a real fsck pass, set both to `u32::MAX`.
pub fn audit(
    fs: &BorrowedFilesystem<'_>,
    max_dirs_visited: u32,
    max_entries_per_dir: u32,
) -> Result<AuditReport> {
    let mut report = AuditReport::default();
    let mut collected: Vec<Anomaly> = Vec::new();
    audit_inner(
        fs,
        max_dirs_visited,
        max_entries_per_dir,
        &mut |_, _, _| {},
        &mut |a| collected.push(a.clone()),
        &mut report,
    )?;
    report.anomalies = collected;
    Ok(report)
}

/// Same walk as [`audit`], but emits progress and findings through
/// caller-supplied closures. The callbacks see each [`Anomaly`] as it
/// is discovered (no buffering of the full list) and per-phase
/// progress so a host UI can render a live progress bar.
///
/// On return, `report.anomalies` is **empty** — findings are delivered
/// only through `on_finding`. The summary counters
/// (`directories_scanned`, `entries_scanned`, `inodes_visited`,
/// `anomalies_found` … via the C ABI helpers) are still populated.
///
/// Phase emission contract:
/// - `Superblock` once at start (0/1 → 1/1) — superblock validity
///   was already checked at mount.
/// - `Directory` per directory popped (`done` = directories scanned
///   so far, `total` = scanned + queue depth).
/// - `Inodes` once around the link-count comparison pass (0/1 → 1/1).
/// - `Finalize` once just before return (0/1 → 1/1).
///
/// `Journal` is **not** emitted here — the FFI shim drives journal
/// replay before calling this function and emits the phase from
/// there.
pub fn audit_with_callbacks<P, F>(
    fs: &BorrowedFilesystem<'_>,
    max_dirs_visited: u32,
    max_entries_per_dir: u32,
    mut on_progress: P,
    mut on_finding: F,
) -> Result<AuditReport>
where
    P: FnMut(FsckPhase, u64, u64),
    F: FnMut(&Anomaly),
{
    let mut report = AuditReport::default();
    on_progress(FsckPhase::Superblock, 0, 1);
    on_progress(FsckPhase::Superblock, 1, 1);

    audit_inner(
        fs,
        max_dirs_visited,
        max_entries_per_dir,
        &mut on_progress,
        &mut on_finding,
        &mut report,
    )?;

    Ok(report)
}

/// Core walk shared by [`audit`] and [`audit_with_callbacks`].
///
/// Findings are emitted through `on_finding`; nothing is pushed onto
/// `report.anomalies` from here. Callers that want the legacy
/// "collect into a vec" behaviour wrap `on_finding` accordingly.
/// The audits compare block bitmaps and descriptor free counts with the
/// blocks they observe. Under BIGALLOC both count clusters, so every group
/// would be reported inconsistent (#75).
pub(crate) fn refuse_bigalloc(fs: &BorrowedFilesystem<'_>) -> Result<()> {
    if fs.sb.feature_ro_compat & crate::features::RoCompat::BIGALLOC.bits() != 0 {
        return Err(crate::error::Error::Unsupported(
            "bigalloc: bitmaps and group free counts are in clusters, which the audit does not model",
        ));
    }
    Ok(())
}

fn audit_inner(
    fs: &BorrowedFilesystem<'_>,
    max_dirs_visited: u32,
    max_entries_per_dir: u32,
    on_progress: &mut dyn FnMut(FsckPhase, u64, u64),
    on_finding: &mut dyn FnMut(&Anomaly),
    report: &mut AuditReport,
) -> Result<()> {
    refuse_bigalloc(fs)?;
    // Observed: ino → reference-count.
    let mut observed: HashMap<u32, u32> = HashMap::new();
    // What each directory's ".." entry CLAIMS the parent is (read off
    // disk). Compared post-walk against `actual_parent` to flag
    // WrongDotDot.
    let mut parent_claim: HashMap<u32, u32> = HashMap::new();
    // The directory that ACTUALLY enqueued each child during the walk
    // — this is the source of truth for "who is your parent?". Built
    // up as we pop work items. Root maps to itself by convention so a
    // corrupted root ".." still flags WrongDotDot.
    let mut actual_parent: HashMap<u32, u32> = HashMap::new();
    // Directories we couldn't fully walk (parse failure, bound cap). Any link-count anomalies that could
    // have been explained by their missing entries are suppressed below.
    let mut incomplete_dirs: std::collections::HashSet<u32> = std::collections::HashSet::new();
    // Directories reported as `UnreadableDirectory`, so the link-count
    // pass does not report the same unreadable inode a second time as a
    // dangling entry.
    let mut unreadable_dirs: std::collections::HashSet<u32> = std::collections::HashSet::new();

    // ino → list of (parent_ino, name_bytes) that reference it. Skips
    // "." / ".." (those are self-references, not aliases). Kept as
    // bytes so non-UTF-8 names (legal on ext4) round-trip; the
    // `DuplicateDirentForDirInode` variant lossy-converts to String at
    // emission time only, since the user-visible report can tolerate
    // U+FFFD where the disk has a non-UTF-8 byte.
    let mut dirent_index: HashMap<u32, Vec<(u32, Vec<u8>)>> = HashMap::new();

    // (ino, parent_ino, dirent_name) — `dirent_name` is the name in
    // `parent_ino` whose dirent points at `ino`. Carried so a
    // `BogusEntry` finding can disambiguate when the parent has
    // multiple hardlinks to the same inode. Empty for the root
    // self-seed (root never triggers BogusEntry — its inode is
    // always a directory).
    let mut work: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    work.push((
        crate::path::EXT4_ROOT_INODE,
        crate::path::EXT4_ROOT_INODE,
        Vec::new(),
    ));
    let mut visited: std::collections::HashSet<u32> = std::collections::HashSet::new();

    let has_filetype = fs.sb.feature_incompat & features::Incompat::FILETYPE.bits() != 0;
    let block_size = fs.sb.block_size();

    // Initial directory progress pulse: 0 of (just root).
    on_progress(FsckPhase::Directory, 0, work.len() as u64);

    while let Some((dir_ino, parent_ino, dirent_name)) = work.pop() {
        if report.directories_scanned >= max_dirs_visited {
            incomplete_dirs.insert(dir_ino);
            break;
        }
        // Only a confirmed directory is marked visited (below, after
        // the type check): a second Directory-typed dirent naming the
        // same regular file must reach the check too and be its own
        // BogusEntry, or repair needs two runs to converge (#325).
        if visited.contains(&dir_ino) {
            continue;
        }
        // Record who really enqueued us. `parent_ino` is the directory
        // we were popped under; for the root self-seed it's root
        // itself. First-seen wins on the rare case a buggy filesystem
        // has the same inode reachable from two different parents
        // (the duplicate-dirent class is detected separately).
        actual_parent.entry(dir_ino).or_insert(parent_ino);
        report.directories_scanned += 1;

        let (inode, raw) = match fs.read_inode_verified(dir_ino) {
            Ok(p) => p,
            Err(e) => {
                incomplete_dirs.insert(dir_ino);
                unreadable_dirs.insert(dir_ino);
                on_finding(&Anomaly::UnreadableDirectory {
                    ino: dir_ino,
                    reason: e.to_string(),
                });
                report.anomalies_count += 1;
                emit_dir_progress(on_progress, report.directories_scanned, work.len());
                continue;
            }
        };
        if !inode.is_dir() {
            // Parent claimed this child was a directory (file_type
            // byte in the dirent) but the inode's mode bits disagree.
            // Carry both inodes plus the dirent name so a repair pass
            // can either rewrite the dirent's file_type byte (precise
            // (parent, name) match avoids hardlink ambiguity) or
            // unlink the dirent.
            let a = Anomaly::BogusEntry {
                parent_ino,
                child_ino: dir_ino,
                name: dirent_name.clone(),
            };
            on_finding(&a);
            report.anomalies_count += 1;
            emit_dir_progress(on_progress, report.directories_scanned, work.len());
            continue;
        }
        visited.insert(dir_ino);

        let mut bad_checksums: Vec<(u64, bool)> = Vec::new();
        let collected = collect_dir_entries_checked(
            fs,
            dir_ino,
            &inode,
            &raw,
            has_filetype,
            block_size,
            Some(&mut |logical, htree| bad_checksums.push((logical, htree))),
        );
        for (logical_block, htree) in bad_checksums {
            let a = Anomaly::DirBlockChecksumMismatch {
                dir_ino,
                logical_block,
                htree,
            };
            on_finding(&a);
            report.anomalies_count += 1;
        }
        let entries = match collected {
            Ok(e) => e,
            Err(e) => {
                incomplete_dirs.insert(dir_ino);
                unreadable_dirs.insert(dir_ino);
                on_finding(&Anomaly::UnreadableDirectory {
                    ino: dir_ino,
                    reason: e.to_string(),
                });
                report.anomalies_count += 1;
                emit_dir_progress(on_progress, report.directories_scanned, work.len());
                continue;
            }
        };

        let mut truncated = false;
        for (n_scanned, entry) in (0u32..).zip(entries) {
            if n_scanned >= max_entries_per_dir {
                truncated = true;
                break;
            }
            report.entries_scanned += 1;

            if entry.name == b"." {
                *observed.entry(dir_ino).or_insert(0) += 1;
                continue;
            }
            if entry.name == b".." {
                parent_claim.insert(dir_ino, entry.inode);
                *observed.entry(entry.inode).or_insert(0) += 1;
                continue;
            }

            *observed.entry(entry.inode).or_insert(0) += 1;
            // Track every real (parent, name) edge so the post-walk
            // pass can flag inodes referenced by more than one dirent.
            dirent_index
                .entry(entry.inode)
                .or_default()
                .push((dir_ino, entry.name.clone()));

            if matches!(entry.file_type, DirEntryType::Directory) {
                work.push((entry.inode, dir_ino, entry.name.clone()));
            }
        }
        if truncated {
            incomplete_dirs.insert(dir_ino);
        }
        emit_dir_progress(on_progress, report.directories_scanned, work.len());
    }

    report.inodes_visited = observed.len() as u32;

    // Inode link-count compare phase.
    let inodes_total = observed.len() as u64;
    on_progress(FsckPhase::Inodes, 0, inodes_total.max(1));

    // Compare observed vs stored. When an inode's reference came from a
    // directory we couldn't fully enumerate, we suppress TooHigh (we
    // under-counted) but still report TooLow (we already saw more than
    // the stored value — the image is genuinely wrong).
    let have_incomplete = !incomplete_dirs.is_empty();
    let dir_nlink = fs.sb.feature_ro_compat & crate::features::RoCompat::DIR_NLINK.bits() != 0;
    let mut inodes_done: u64 = 0;
    let mut last_tick = Stopwatch::start();
    let tick = Duration::from_millis(500);
    for (&ino, &count) in observed.iter() {
        match fs.read_inode_verified(ino) {
            Ok((inode, raw)) => {
                audit_extent_blocks(fs, ino, &inode, on_finding, report);
                audit_blocks_count(fs, ino, &inode, &raw, on_finding, report);
                let stored = inode.links_count;
                if stored == 0 {
                    let a = Anomaly::DanglingEntry {
                        parent_ino: 0,
                        child_ino: ino,
                        observed: count,
                    };
                    on_finding(&a);
                    report.anomalies_count += 1;
                    continue;
                }
                // On a DIR_NLINK volume a directory count of 1 means "not
                // known" (the format documentation's `i_links_count` entry:
                // a count past MAX_LINKS is stored as 1, and removing a
                // subdirectory never moves it), not a count that is too
                // low.
                let uncounted = stored == 1 && inode.is_dir() && dir_nlink;
                if (stored as u32) < count && !uncounted {
                    let a = Anomaly::LinkCountTooLow {
                        ino,
                        stored,
                        observed: count,
                    };
                    on_finding(&a);
                    report.anomalies_count += 1;
                }
                if (stored as u32) > count && !have_incomplete {
                    let a = Anomaly::LinkCountTooHigh {
                        ino,
                        stored,
                        observed: count,
                    };
                    on_finding(&a);
                    report.anomalies_count += 1;
                }
            }
            Err(_) if unreadable_dirs.contains(&ino) => {
                // Already reported by the walk as an unreadable directory.
            }
            Err(_) => {
                // Unreadable inode that somebody linked to. Surface
                // observed = 0 as a sentinel meaning "rescue not safe"
                // — repair_link_count refuses observed == 0 already,
                // so the rescue path correctly leaves this case alone.
                let a = Anomaly::DanglingEntry {
                    parent_ino: 0,
                    child_ino: ino,
                    observed: 0,
                };
                on_finding(&a);
                report.anomalies_count += 1;
            }
        }
        inodes_done += 1;
        if last_tick.elapsed() >= tick {
            on_progress(FsckPhase::Inodes, inodes_done, inodes_total.max(1));
            last_tick = Stopwatch::start();
        }
    }

    // Surface inodes referenced by more than one dirent that are
    // themselves directories. Multi-link is fine for files (POSIX
    // hardlinks) but illegal for dirs; the canonical case here is the
    // pre-fix `apply_mkdir` allocator bug which left N siblings all
    // pointing at the same inode. Detection runs over the index built
    // during the walk; emission order is sorted so repair has a
    // deterministic "keep first" choice.
    let mut dup_keys: Vec<u32> = dirent_index
        .iter()
        .filter_map(|(ino, refs)| if refs.len() > 1 { Some(*ino) } else { None })
        .collect();
    dup_keys.sort_unstable();
    for ino in dup_keys {
        // Only directories trip the alias rule. Files with multiple
        // dirents are normal hardlinks and already covered by the
        // link-count comparison above.
        let is_dir = match fs.read_inode_verified(ino) {
            Ok((inode, _)) => inode.is_dir(),
            // Unreadable inodes were already reported as DanglingEntry;
            // skip here rather than double-count.
            Err(_) => continue,
        };
        if !is_dir {
            continue;
        }
        let mut refs = dirent_index.get(&ino).cloned().unwrap_or_default();
        refs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let dirents: Vec<(u32, String)> = refs
            .into_iter()
            .map(|(p, n)| (p, String::from_utf8_lossy(&n).into_owned()))
            .collect();
        let a = Anomaly::DuplicateDirentForDirInode { ino, dirents };
        on_finding(&a);
        report.anomalies_count += 1;
    }

    // Check `..` claims against the actual enqueueing parent. Root
    // is special-cased to compare against itself (ext4 convention:
    // root's ".." points at root). For every other directory we
    // compare against `actual_parent` — the directory that enqueued
    // it during the walk. A directory we never reached has no
    // entry in `actual_parent`; we skip those (any anomaly inside an
    // unreachable subtree is invisible to the audit by definition).
    for (&dir_ino, &claimed) in parent_claim.iter() {
        let truth = if dir_ino == crate::path::EXT4_ROOT_INODE {
            crate::path::EXT4_ROOT_INODE
        } else {
            match actual_parent.get(&dir_ino) {
                Some(&p) => p,
                None => continue,
            }
        };
        if claimed != truth {
            let a = Anomaly::WrongDotDot {
                dir_ino,
                claims: claimed,
                actual_parent: truth,
            };
            on_finding(&a);
            report.anomalies_count += 1;
        }
    }

    on_progress(FsckPhase::Inodes, inodes_total.max(1), inodes_total.max(1));

    // Free-count drift scan. Walks every group's block + inode bitmaps,
    // counts the free bits, compares against the descriptors and the
    // superblock. Emits per-group + per-superblock drift findings as
    // it goes. Folded under the existing Inodes phase rather than its
    // own phase so the C ABI's locked phase enum doesn't need
    // extending.
    audit_free_counts(fs, on_finding, report)?;

    on_progress(FsckPhase::Finalize, 0, 1);
    on_progress(FsckPhase::Finalize, 1, 1);

    Ok(())
}

/// Report each index and leaf block of `inode` whose checksum is at the block's end
/// and not after its last entry slot: Linux refuses such a block. A tree that cannot be
/// walked or a block that cannot be read is not this finding's to say.
fn audit_extent_blocks(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    inode: &crate::inode::Inode,
    on_finding: &mut dyn FnMut(&Anomaly),
    report: &mut AuditReport,
) {
    if !fs.csum.enabled || !inode.has_extents() {
        return;
    }
    let Ok((_, nodes)) =
        crate::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), fs.sb.block_size())
    else {
        return;
    };
    for block in nodes {
        let Ok(bytes) = fs.read_block(block) else {
            continue;
        };
        if fs.csum.extent_tail_place(ino, inode.generation, &bytes) == ExtentTailPlace::OldPlace {
            on_finding(&Anomaly::ExtentBlockChecksumMisplaced { ino, block });
            report.anomalies_count += 1;
        }
    }
}

/// Report `inode` when its `i_blocks` is not the count of the blocks it holds. A tree
/// that cannot be walked is not this finding's to say. When its xattrs cannot be read,
/// so the EA-inode charge is not known, what the tree and the xattr block hold is still
/// a floor: an `i_blocks` below it is reported, with `held` that floor.
fn audit_blocks_count(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    inode: &Inode,
    raw: &[u8],
    on_finding: &mut dyn FnMut(&Anomaly),
    report: &mut AuditReport,
) {
    let charge = ea_inode_charge(fs.dev.as_ref(), &fs.sb, inode, raw).ok();
    let Ok(held) = blocks_held(fs.dev.as_ref(), &fs.sb, inode, charge.unwrap_or(0)) else {
        return;
    };
    let held = i_blocks_for(&fs.sb, inode, held);
    let wrong = match charge {
        Some(_) => held != inode.blocks,
        None => inode.blocks < held,
    };
    if wrong {
        on_finding(&Anomaly::BlocksCountWrong {
            ino,
            stored: inode.blocks,
            held,
        });
        report.anomalies_count += 1;
    }
}

/// `blocks` filesystem blocks in `inode`'s `i_blocks` units: filesystem blocks when the
/// inode is flagged `HUGE_FILE` on a `huge_file` volume, 512-byte sectors otherwise
/// (the format documentation's `i_blocks_lo` entry).
pub(crate) fn i_blocks_for(sb: &Superblock, inode: &Inode, blocks: u64) -> u64 {
    let huge = sb.feature_ro_compat & features::RoCompat::HUGE_FILE.bits() != 0
        && inode.flags & crate::inode::InodeFlags::HUGE_FILE.bits() != 0;
    if huge {
        blocks
    } else {
        blocks.saturating_mul(u64::from(sb.block_size()) / 512)
    }
}

/// How many filesystem blocks `inode` holds, as `i_blocks` counts them: the data
/// blocks its extent tree or block map points at, the tree's index and leaf blocks or
/// the map's indirect blocks, its external xattr block, and `ea_charge`, the blocks of
/// the xattr values it owns in EA inodes ([`ea_inode_charge`]). An inode whose data
/// lives in `i_block` -- inline data, a fast symlink, a device -- holds no data blocks.
pub(crate) fn blocks_held(
    dev: &dyn crate::block_io::BlockDevice,
    sb: &Superblock,
    inode: &Inode,
    ea_charge: u64,
) -> Result<u64> {
    let block_size = sb.block_size();
    // A symlink target shorter than `i_block` is held in it (the format
    // documentation, "Symbolic Links"). One of no length is not: e2fsck reads
    // such a symlink's `i_block` as a block map.
    let fast_symlink =
        inode.is_symlink() && !inode.has_extents() && inode.size > 0 && inode.size < 60;
    let mapped = (inode.is_file() || inode.is_dir() || inode.is_symlink())
        && !inode.has_inline_data()
        && !fast_symlink;
    let data = if !mapped {
        0
    } else if inode.has_extents() {
        let (extents, nodes) =
            crate::extent::collect_all_with_nodes(&inode.block, dev, block_size)?;
        extents.iter().map(|e| u64::from(e.length)).sum::<u64>() + nodes.len() as u64
    } else {
        let map = crate::indirect_mut::collect_for_free(&inode.block, block_size, u32::MAX, dev)?;
        map.data_runs.iter().map(|r| u64::from(r.len)).sum::<u64>()
            + map.indirect_blocks.len() as u64
    };
    Ok(data + u64::from(inode.file_acl != 0) + ea_charge)
}

/// The blocks `inode`'s `i_blocks` is charged for the xattr values it owns in EA
/// inodes, on an `ea_inode` volume: each value's length rounded up to whole blocks.
/// Zero on any other volume. An error when its in-inode xattrs or its xattr block
/// cannot be read. `raw` is the inode's bytes, for its in-inode xattrs.
///
/// The charge was observed, not documented: on an `ea_inode` volume e2fsprogs made,
/// `e2fsck -fn` accepts an owner's `i_blocks` only with each such value counted this
/// way (review of #715).
pub(crate) fn ea_inode_charge(
    dev: &dyn crate::block_io::BlockDevice,
    sb: &Superblock,
    inode: &Inode,
    raw: &[u8],
) -> Result<u64> {
    if sb.feature_incompat & features::Incompat::EA_INODE.bits() == 0 {
        return Ok(0);
    }
    let block_size = u64::from(sb.block_size());
    Ok(
        crate::xattr::read_all(dev, inode, raw, sb.inode_size, sb.block_size())?
            .iter()
            .filter(|e| e.value_inum != 0)
            .map(|e| u64::from(e.value_size).div_ceil(block_size))
            .sum(),
    )
}

/// Whether an extent block's header and entries are sound: its magic, its entry count
/// and capacity as Linux accepts them, its depth against what its parent says (`depth`:
/// 0 for a leaf), and its entries in order and not overlapping. A repair that restamps a
/// block takes only one that passes, as e2fsck's would not stamp over what it means to
/// rebuild.
fn extent_block_is_sound(block: &[u8], block_size: usize, depth: u16) -> bool {
    let word = |at: usize| usize::from(u16::from_le_bytes([block[at], block[at + 1]]));
    if block.len() != block_size || word(0) != usize::from(crate::extent::EXT4_EXT_MAGIC) {
        return false;
    }
    let (entries, max, own_depth) = (word(2), word(4), word(6));
    let capacity =
        (block_size - crate::extent::EXT4_EXT_NODE_SIZE) / crate::extent::EXT4_EXT_NODE_SIZE;
    if entries > max
        || max > capacity
        || max + 2 < capacity
        || own_depth > 5
        || own_depth != usize::from(depth)
    {
        return false;
    }
    let mut last: Option<u32> = None;
    // Where the entry before a leaf's own ends: the next must start at or after it.
    let mut end: u64 = 0;
    for i in 0..entries {
        let at = crate::extent::EXT4_EXT_NODE_SIZE * (1 + i);
        let logical = u32::from_le_bytes(block[at..at + 4].try_into().unwrap());
        if last.is_some_and(|before| logical <= before) {
            return false;
        }
        last = Some(logical);
        if depth == 0 {
            let raw = u32::from(u16::from_le_bytes([block[at + 4], block[at + 5]]));
            // 32768 and over is an uninitialised extent of the length past it.
            let length = if raw > 32768 { raw - 32768 } else { raw };
            if length == 0 || u64::from(logical) < end {
                return false;
            }
            end = u64::from(logical) + u64::from(length);
        }
    }
    true
}

/// Every index and leaf block below `inode`'s root, with the depth its parent says it
/// has (0 for a leaf). Each is read once. An error is any block that cannot be read or
/// whose header cannot be followed.
fn extent_nodes_with_depth(fs: &BorrowedFilesystem<'_>, inode: &Inode) -> Result<Vec<(u64, u16)>> {
    let root_depth = u16::from_le_bytes([inode.block[6], inode.block[7]]);
    let bs = fs.sb.block_size() as usize;
    let mut found: Vec<(u64, u16)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let children = |node: &[u8]| -> Vec<u64> {
        let entries = usize::from(u16::from_le_bytes([node[2], node[3]]))
            .min(node.len() / crate::extent::EXT4_EXT_NODE_SIZE - 1);
        (0..entries)
            .map(|i| {
                let at = crate::extent::EXT4_EXT_NODE_SIZE * (1 + i);
                u64::from(u32::from_le_bytes(node[at + 4..at + 8].try_into().unwrap()))
                    | (u64::from(u16::from_le_bytes([node[at + 8], node[at + 9]])) << 32)
            })
            .collect()
    };
    if root_depth == 0 {
        return Ok(found);
    }
    let mut stack: Vec<(u64, u16)> = children(&inode.block)
        .into_iter()
        .map(|b| (b, root_depth - 1))
        .collect();
    while let Some((block, depth)) = stack.pop() {
        if !seen.insert(block) {
            continue;
        }
        found.push((block, depth));
        if depth > 0 {
            let bytes = fs.read_block(block)?;
            if bytes.len() != bs {
                return Err(Error::Corrupt("extent block has the wrong length"));
            }
            stack.extend(children(&bytes).into_iter().map(|b| (b, depth - 1)));
        }
    }
    Ok(found)
}

/// Run `repair` on every `ExtentBlockChecksumMisplaced` finding. One that cannot be
/// repaired because its file cannot be read or written does not stop the rest: it is
/// skipped, named to `on_skipped`, and still found by the re-scan.
fn repair_extent_findings(
    findings: &[Anomaly],
    report: &mut AuditReport,
    on_skipped: &mut dyn FnMut(u32, u64, &Error),
    mut repair: impl FnMut(u32, u64, &mut AuditReport) -> Result<()>,
) {
    for finding in findings {
        if let Anomaly::ExtentBlockChecksumMisplaced { ino, block } = finding {
            if let Err(error) = repair(*ino, *block, report) {
                on_skipped(*ino, *block, &error);
            }
        }
    }
}

/// Repair an `ExtentBlockChecksumMisplaced` finding: the block still belongs to the inode,
/// still has its checksum at its end, and is sound; it is then stamped where the format
/// puts it, which clears the old place.
fn repair_extent_block_checksum(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    block: u64,
    report: &mut AuditReport,
) -> Result<()> {
    let (inode, _) = fs.read_inode_verified(ino)?;
    if !inode.has_extents() {
        return Ok(());
    }
    let nodes = extent_nodes_with_depth(fs, &inode)?;
    let Some(&(_, depth)) = nodes.iter().find(|(b, _)| *b == block) else {
        return Ok(());
    };
    let mut buf = BlockBuffer::new(fs.sb.block_size());
    let bytes = buf.get_mut(fs, block)?;
    if fs.csum.extent_tail_place(ino, inode.generation, bytes) != ExtentTailPlace::OldPlace
        || !extent_block_is_sound(bytes, fs.sb.block_size() as usize, depth)
    {
        return Ok(());
    }
    fs.stamp_extent_tail(ino, inode.generation, bytes)?;
    fs.commit_block_buffer(buf)?;
    report.repaired_count += 1;
    Ok(())
}

/// Walk every block group's bitmaps, count free bits, and emit
/// drift findings against the on-disk descriptors and superblock.
/// Detection only — repair is wired through `audit_with_repair`.
///
/// The bits past a group's actual block/inode range are reserved as
/// "always allocated" (set to 1) on a healthy ext4 image; we only
/// count zero bits within `[0, group_size_bits)` to mirror that
/// convention so a partial last group doesn't get double-counted.
fn audit_free_counts(
    fs: &BorrowedFilesystem<'_>,
    on_finding: &mut dyn FnMut(&Anomaly),
    report: &mut AuditReport,
) -> Result<()> {
    let bpg = fs.sb.blocks_per_group as u64;
    let ipg = fs.sb.inodes_per_group as u64;
    let total_blocks = fs.sb.blocks_count;
    let first_data = fs.sb.first_data_block as u64;

    // Re-read BGDs and SB from disk for each scan rather than
    // trusting `fs.groups` / `fs.sb` (mount-time snapshots, never
    // mutated). The post-repair re-scan needs the patched values to
    // avoid re-emitting drift findings the repair pass just fixed.
    // Every read here, the bitmaps and these descriptors alike, goes
    // through `fs.dev`, which the mount wrapped in a `CachedDevice`
    // (`Filesystem::mount_inner`); that cache holds the pinned
    // post-commit, pre-checkpoint bytes, so both halves of the compare
    // see the same point in time.
    let live_groups = bgd::read_all(fs.dev.as_ref(), &fs.sb, &fs.csum)?;
    let live_sb = Superblock::read(fs.dev.as_ref())?;

    let mut sum_free_blocks: u64 = 0;
    let mut sum_free_inodes: u64 = 0;

    for (gi, bg) in live_groups.iter().enumerate() {
        // Block bitmap: count zero bits across the bytes covering the
        // bits that actually correspond to this group's blocks. The
        // last group may be partial. The post-repair re-scan sees the
        // pinned post-commit bytes here because the cache is in the
        // device: `fs.read_block` is `fs.dev.read_at` with the offset
        // worked out, and neither can skip the `CachedDevice`. Seeing the
        // stale on-disk image would mean reaching past it deliberately,
        // and nothing here does (#152).
        let group_first_block = first_data + gi as u64 * bpg;
        let group_block_count = std::cmp::min(bpg, total_blocks.saturating_sub(group_first_block));
        //
        // A BLOCK_UNINIT group's bitmap block is unspecified — mke2fs
        // never writes it — so it is rebuilt from the group's metadata,
        // exactly as the allocator reads it, rather than counted (#391).
        let block_bitmap = if bg.flags().contains(bgd::BgdFlags::BLOCK_UNINIT) {
            crate::alloc::uninit_block_bitmap(&fs.sb, &live_groups, gi as u32)
        } else {
            fs.read_block(bg.block_bitmap)?
        };
        let observed_blocks = count_zero_bits_le(&block_bitmap, group_block_count as u32);

        // Inode bitmap: every group has exactly inodes_per_group
        // inodes (the ext4 layout doesn't leave a partial last group
        // for inodes; the trailing bits are reserved-as-1). An
        // INODE_UNINIT group has every inode free, whatever its
        // unwritten bitmap block holds.
        let observed_inodes = if bg.flags().contains(bgd::BgdFlags::INODE_UNINIT) {
            ipg as u32
        } else {
            let inode_bitmap = fs.read_block(bg.inode_bitmap)?;
            count_zero_bits_le(&inode_bitmap, ipg as u32)
        };

        sum_free_blocks += observed_blocks as u64;
        sum_free_inodes += observed_inodes as u64;

        if observed_blocks != bg.free_blocks_count || observed_inodes != bg.free_inodes_count {
            let a = Anomaly::BlockGroupFreeCountDrift {
                group_index: gi as u32,
                stored_blocks: bg.free_blocks_count,
                observed_blocks,
                stored_inodes: bg.free_inodes_count,
                observed_inodes,
            };
            on_finding(&a);
            report.anomalies_count += 1;
        }
    }

    // SB totals. Compare against the BITMAP-derived sum, not the
    // descriptor-derived sum — a torn SB write can leave the SB
    // disagreeing with descriptors that themselves agree with the
    // bitmaps. We want the truth.
    if sum_free_blocks != live_sb.free_blocks_count
        || (sum_free_inodes as u32) != live_sb.free_inodes_count
    {
        let a = Anomaly::SuperblockFreeCountDrift {
            stored_blocks: live_sb.free_blocks_count,
            observed_blocks: sum_free_blocks,
            stored_inodes: live_sb.free_inodes_count,
            observed_inodes: sum_free_inodes as u32,
        };
        on_finding(&a);
        report.anomalies_count += 1;
    }
    Ok(())
}

/// Count zero (= free) bits inside the first `total_bits` bits of a
/// little-endian bitmap. Bits beyond `total_bits` are treated as
/// "reserved/allocated" and are NOT counted, even when the bitmap
/// happens to have them at zero — matches the ext4 convention for
/// trailing reserved bits in a partial group.
pub(crate) fn count_zero_bits_le(buf: &[u8], total_bits: u32) -> u32 {
    let full_bytes = (total_bits / 8) as usize;
    let mut free: u32 = 0;
    for i in 0..full_bytes {
        if i >= buf.len() {
            break;
        }
        free += buf[i].count_zeros();
    }
    let leftover_bits = total_bits % 8;
    if leftover_bits > 0 && full_bytes < buf.len() {
        let last = buf[full_bytes];
        let mask = (1u8 << leftover_bits) - 1;
        let ones_in_used_bits = (last & mask).count_ones();
        free += leftover_bits - ones_in_used_bits;
    }
    free
}

fn emit_dir_progress(
    on_progress: &mut dyn FnMut(FsckPhase, u64, u64),
    scanned: u32,
    queue_len: usize,
) {
    let done = scanned as u64;
    let total = done + queue_len as u64;
    on_progress(FsckPhase::Directory, done, total);
}

fn collect_dir_entries(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    inode: &Inode,
    inode_raw: &[u8],
    has_filetype: bool,
    block_size: u32,
) -> Result<Vec<crate::dir::DirEntry>> {
    collect_dir_entries_checked(fs, ino, inode, inode_raw, has_filetype, block_size, None)
}

/// What a directory block's checksum says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirBlockChecksum {
    /// Nothing to check: no `metadata_csum`, or no tail in this block.
    Unchecked,
    /// The stored checksum matches the block.
    Matches,
    /// The stored checksum does not match; `htree` when the block is an
    /// htree index and the checksum is its `dx_tail`'s.
    Mismatch { htree: bool },
}

/// Check logical block `logical` of directory `dir_ino` against its
/// checksum, as e2fsck's pass 2 does.
///
/// An htree index block is checked as one: block 0 of an indexed directory
/// is the dx_root and a block whose first record is an empty entry spanning
/// it is a dx_node (`BorrowedFilesystem::is_htree_index_block`, the format's rule).
/// Its checksum is the `dx_tail`'s, and only a count/limit pair that leaves
/// exactly room for one says there is a tail to check: the format
/// documentation places `struct dx_tail` right after the `limit` entries a
/// block holds. A kernel-grown dx_root ends
/// in bytes that look like a dirent tail (#233), which is why the index
/// test comes first.
fn dir_block_checksum(
    fs: &BorrowedFilesystem<'_>,
    dir_ino: u32,
    dir: &Inode,
    logical: u64,
    block: &[u8],
) -> DirBlockChecksum {
    if !fs.csum.enabled {
        return DirBlockChecksum::Unchecked;
    }
    if BorrowedFilesystem::is_htree_index_block(dir, logical, block) {
        let count_offset = if logical == 0 {
            // dx_root_info's length byte; the format fixes it at 8.
            if block.get(29) != Some(&8) {
                return DirBlockChecksum::Unchecked;
            }
            32
        } else {
            8
        };
        let Some(pair) = block.get(count_offset..count_offset + 2) else {
            return DirBlockChecksum::Unchecked;
        };
        let limit = u16::from_le_bytes([pair[0], pair[1]]) as usize;
        if count_offset + limit * 8 + 8 != block.len() {
            return DirBlockChecksum::Unchecked;
        }
        return match fs
            .csum
            .verify_dx_tail(dir_ino, dir.generation, block, count_offset)
        {
            Some(true) => DirBlockChecksum::Matches,
            Some(false) => DirBlockChecksum::Mismatch { htree: true },
            None => DirBlockChecksum::Unchecked,
        };
    }
    if !dir::has_csum_tail(block) {
        return DirBlockChecksum::Unchecked;
    }
    if fs
        .csum
        .verify_dir_entry_tail(dir_ino, dir.generation, block)
    {
        DirBlockChecksum::Matches
    } else {
        DirBlockChecksum::Mismatch { htree: false }
    }
}

/// Whether a repair may edit this directory block and restamp it.
///
/// Only a block whose checksum matches, or that has none to check. A block
/// whose checksum fails has been reported as a `DirBlockChecksumMismatch`,
/// and the repair pass fixes those before any other directory edit, so a
/// block that still fails here is one that repair declined: restamping it
/// would bless whatever it holds with a valid checksum and destroy the
/// evidence (#344, the fsck twin of #161 and #322).
fn may_restamp(
    fs: &BorrowedFilesystem<'_>,
    dir_ino: u32,
    dir: &Inode,
    logical: u64,
    block: &[u8],
) -> bool {
    !matches!(
        dir_block_checksum(fs, dir_ino, dir, logical, block),
        DirBlockChecksum::Mismatch { .. }
    )
}

/// Whether a linear directory block with a dirent tail passes the
/// structural checks e2fsck makes before it will only fix the checksum:
/// every record's `rec_len` is at least 8, a multiple of 4 and inside the
/// block, its name fits in it, and the chain ends exactly at the tail.
fn dir_block_passes_checks(block: &[u8], has_filetype: bool) -> bool {
    let Some(end) = block.len().checked_sub(12) else {
        return false;
    };
    let mut off = 0usize;
    while off < end {
        if off + 8 > end {
            return false;
        }
        let rec_len = u16::from_le_bytes([block[off + 4], block[off + 5]]) as usize;
        if rec_len < 8 || !rec_len.is_multiple_of(4) || off + rec_len > end {
            return false;
        }
        let name_len = if has_filetype {
            block[off + 6] as usize
        } else {
            ((block[off + 7] as usize) << 8) | block[off + 6] as usize
        };
        if 8 + name_len > rec_len {
            return false;
        }
        off += rec_len;
    }
    off == end
}

/// [`collect_dir_entries`], reporting every block whose checksum does not
/// match through `on_bad_checksum(logical, htree)` when one is given.
/// `inode_raw` is the directory's on-disk inode, for the `system.data`
/// xattr an inline directory's entries continue into.
fn collect_dir_entries_checked(
    fs: &BorrowedFilesystem<'_>,
    dir_ino: u32,
    inode: &Inode,
    inode_raw: &[u8],
    has_filetype: bool,
    block_size: u32,
    mut on_bad_checksum: Option<&mut dyn FnMut(u64, bool)>,
) -> Result<Vec<crate::dir::DirEntry>> {
    if inode.has_inline_data() {
        // `.` and `..` synthesised, entries from byte 4 and then from the
        // `system.data` continuation (#427).
        return crate::inline_data::read_dir(
            fs.dev.as_ref(),
            dir_ino,
            inode,
            inode_raw,
            fs.sb.inode_size,
            block_size,
            has_filetype,
        );
    }
    let mut entries = Vec::new();
    // Extent-mapped or block-mapped (ext2, ext3): both are read. The walk
    // used to refuse a block-mapped directory, so on those volumes it
    // examined nothing below the root (#445).
    let total_blocks = inode.size.div_ceil(block_size as u64);
    let mut buf = vec![0u8; block_size as usize];
    for logical in 0..total_blocks {
        let Some(phys) = crate::indirect::map_logical_any(
            &inode.block,
            inode.flags,
            fs.dev.as_ref(),
            block_size,
            logical,
        )?
        else {
            continue;
        };
        let offset = phys
            .checked_mul(block_size as u64)
            .ok_or(Error::Corrupt("audit: dir block offset overflow"))?;
        fs.dev.read_at(offset, &mut buf)?;
        if let Some(on_bad_checksum) = on_bad_checksum.as_mut() {
            if let DirBlockChecksum::Mismatch { htree } =
                dir_block_checksum(fs, dir_ino, inode, logical, &buf)
            {
                on_bad_checksum(logical, htree);
            }
        }
        for entry in DirBlockIter::new(&buf, has_filetype) {
            // Ignore parse errors on dx_root first block of indexed dirs.
            // `break`, not `continue`: the iterator does not advance past
            // a record it refused, so `continue` asked it for the same
            // record forever and the audit never returned.
            match entry {
                Ok(e) => entries.push(e),
                Err(_) if logical == 0 => break,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(entries)
}

/// Audit, then optionally repair the subset of anomalies the repair
/// pass knows how to fix. When `repair == false` this is the read+write
/// equivalent of [`audit_with_callbacks`] — same findings, no disk
/// mutation. When `repair == true`, after the read pass completes the
/// function walks `report.anomalies` and commits a fix per repairable
/// finding through the journal writer.
///
/// Repairable today:
/// - [`Anomaly::DuplicateDirentForDirInode`]: keeps `dirents[0]`, removes
///   the rest from their respective parent directories, then recomputes
///   the surviving directory's `i_links_count` from a fresh count of its
///   subdirectories.
/// - [`Anomaly::LinkCountTooLow`] / [`Anomaly::LinkCountTooHigh`]: writes
///   the observed count back into `i_links_count`.
/// - [`Anomaly::DirBlockChecksumMismatch`] on a linear block that passes
///   the structural checks: recomputes its checksum. No repair restamps a
///   directory block whose checksum fails otherwise (#344).
///
/// Repairs run in e2fsck's order: directory-block checksums, then dirent
/// edits, then counts, re-counted after the edits when any landed.
///
/// Each repair commit is its own [`BlockBuffer`] transaction. Crash
/// mid-pass: the surviving on-disk state is the union of fixes that
/// committed up to that point; subsequent fsck runs continue from
/// there. `report.repaired_count` reflects how many fixes actually
/// landed (0 if `repair == false`).
///
/// The `findings` collected via `on_finding` and the `report.anomalies`
/// vec follow the same population contract as [`audit`] /
/// [`audit_with_callbacks`]: whichever caller wires up the closure
/// gets the streaming events; the returned report counts are always
/// authoritative.
pub fn audit_with_repair<P, F>(
    fs: &BorrowedFilesystem<'_>,
    max_dirs_visited: u32,
    max_entries_per_dir: u32,
    on_progress: P,
    on_finding: F,
    repair: bool,
) -> Result<AuditReport>
where
    P: FnMut(FsckPhase, u64, u64),
    F: FnMut(&Anomaly),
{
    audit_with_repair_naming_skipped(
        fs,
        max_dirs_visited,
        max_entries_per_dir,
        on_progress,
        on_finding,
        |_, _, _| {},
        repair,
    )
}

/// [`audit_with_repair`], for `fsck.ext4`: `on_skipped` is given each extent block a
/// repair pass left alone because it could not repair it, as the inode, the block and
/// why. The pass goes on to the rest, and the block is still reported by the re-scan.
#[doc(hidden)]
pub fn audit_with_repair_naming_skipped<P, F, S>(
    fs: &BorrowedFilesystem<'_>,
    max_dirs_visited: u32,
    max_entries_per_dir: u32,
    mut on_progress: P,
    mut on_finding: F,
    mut on_skipped: S,
    repair: bool,
) -> Result<AuditReport>
where
    P: FnMut(FsckPhase, u64, u64),
    F: FnMut(&Anomaly),
    S: FnMut(u32, u64, &Error),
{
    // Refuse repair before any scanning. The full walk is expensive, and
    // a refused repair shouldn't look like a partially-successful audit
    // to the caller.
    //
    // THE SAME GUARD AS EVERY OTHER WRITE. This used to check only that
    // the device was writable, so a volume with a feature this driver
    // does not maintain -- which refuses a create -- was repaired, and
    // unjournaled, because the mount opens no journal writer on such a
    // volume (#119). `refuse_write` still answers a read-only device with
    // `ReadOnly`.
    let _write_guard = if repair { Some(fs.lock_write()?) } else { None };
    if repair {
        fs.refuse_write()?;
    }

    let mut report = AuditReport::default();
    on_progress(FsckPhase::Superblock, 0, 1);
    on_progress(FsckPhase::Superblock, 1, 1);

    // Buffer findings locally so the repair pass can iterate them
    // without re-walking. The caller's closure still sees each finding
    // streamed as it's discovered — we tee through `on_finding`.
    let mut collected: Vec<Anomaly> = Vec::new();
    audit_inner(
        fs,
        max_dirs_visited,
        max_entries_per_dir,
        &mut on_progress,
        &mut |a| {
            on_finding(a);
            collected.push(a.clone());
        },
        &mut report,
    )?;

    // Snapshot the pre-repair count before anything mutates state.
    // Even non-repair runs get this for symmetry — both fields will
    // hold the same number on a `repair = false` call.
    report.initial_anomalies_count = report.anomalies_count;

    if !repair {
        report.anomalies = collected;
        return Ok(report);
    }

    // For directories that ALSO appear in a DuplicateDirentForDirInode
    // finding, the captured `actual_parent` is the parent the walker
    // saw first — which may not be the one that survives dedup
    // (`repair_duplicate_dir_inode` keeps `dirents[0]`). Override the
    // WrongDotDot target with the post-dedup surviving parent so we
    // don't rewrite `..` to point at the alias we just removed.
    let surviving_parent_after_dedup: HashMap<u32, u32> = collected
        .iter()
        .filter_map(|a| match a {
            Anomaly::DuplicateDirentForDirInode { ino, dirents } if !dirents.is_empty() => {
                Some((*ino, dirents[0].0))
            }
            _ => None,
        })
        .collect();

    // In e2fsck's order. Directory blocks first (pass 2): their checksums
    // before anything edits them, so every later edit meets a block that
    // verifies or one repair declined and must leave alone (#344). Then
    // the dirent edits (passes 2 and 3). Then the counts (passes 4 and 5),
    // judged against the tree those edits left: a wrong `..` moves one
    // reference from the directory it claims to the true parent, and
    // counts taken before it is fixed would be "repaired" to match the
    // mistake.
    for finding in &collected {
        if let Anomaly::DirBlockChecksumMismatch {
            dir_ino,
            logical_block,
            htree,
        } = finding
        {
            repair_dir_block_checksum(fs, *dir_ino, *logical_block, *htree, &mut report)?;
        }
    }
    // Extent blocks next: a tree's nodes are read by every later edit, and each is
    // stamped only if its checksum holds at the end and the rest of it is sound.
    repair_extent_findings(
        &collected,
        &mut report,
        &mut on_skipped,
        |ino, block, report| repair_extent_block_checksum(fs, ino, block, report),
    );
    let before_dirent_edits = report.repaired_count;
    for finding in &collected {
        match finding {
            Anomaly::DuplicateDirentForDirInode { ino, dirents } => {
                repair_duplicate_dir_inode(fs, *ino, dirents, &mut report)?;
            }
            Anomaly::WrongDotDot {
                dir_ino,
                claims: _,
                actual_parent,
            } => {
                let target_parent = surviving_parent_after_dedup
                    .get(dir_ino)
                    .copied()
                    .unwrap_or(*actual_parent);
                repair_wrong_dotdot(fs, *dir_ino, target_parent, &mut report)?;
            }
            Anomaly::BogusEntry {
                parent_ino,
                child_ino,
                name,
            } => {
                repair_bogus_entry(fs, *parent_ino, *child_ino, name, &mut report)?;
            }
            _ => {}
        }
    }
    // The counts as the edited tree has them. Unchanged when no dirent was
    // edited, so the common case walks once.
    let counts_from: Vec<Anomaly> = if report.repaired_count == before_dirent_edits {
        collected.clone()
    } else {
        let mut recount = Vec::new();
        audit_inner(
            fs,
            max_dirs_visited,
            max_entries_per_dir,
            &mut on_progress,
            &mut |a| recount.push(a.clone()),
            &mut AuditReport::default(),
        )?;
        recount
    };
    for finding in &counts_from {
        match finding {
            Anomaly::LinkCountTooLow {
                ino,
                stored: _,
                observed,
            }
            | Anomaly::LinkCountTooHigh {
                ino,
                stored: _,
                observed,
            } => {
                repair_link_count(fs, *ino, *observed, &mut report)?;
            }
            Anomaly::DanglingEntry {
                parent_ino: _,
                child_ino,
                observed,
            } => {
                // Rescue: write observed into the inode's links_count
                // when the inode is readable. The unreadable case
                // arrives with observed = 0 and repair_link_count
                // refuses that, leaving the anomaly for a future
                // orphan-list / lost+found path.
                repair_link_count(fs, *child_ino, *observed, &mut report)?;
            }
            Anomaly::BlockGroupFreeCountDrift {
                group_index,
                stored_blocks,
                observed_blocks,
                stored_inodes,
                observed_inodes,
            } => {
                repair_block_group_free_counts(
                    fs,
                    *group_index,
                    *stored_blocks,
                    *observed_blocks,
                    *stored_inodes,
                    *observed_inodes,
                    &mut report,
                )?;
            }
            Anomaly::SuperblockFreeCountDrift {
                stored_blocks,
                observed_blocks,
                stored_inodes,
                observed_inodes,
            } => {
                repair_superblock_free_counts(
                    fs,
                    *stored_blocks,
                    *observed_blocks,
                    *stored_inodes,
                    *observed_inodes,
                    &mut report,
                )?;
            }
            Anomaly::DirBlockChecksumMismatch { .. }
            | Anomaly::ExtentBlockChecksumMisplaced { .. }
            | Anomaly::UnreadableDirectory { .. }
            | Anomaly::BlocksCountWrong { .. }
            | Anomaly::DuplicateDirentForDirInode { .. }
            | Anomaly::WrongDotDot { .. }
            | Anomaly::BogusEntry { .. } => {}
        }
    }

    // Post-repair re-scan. Walking the tree again is expensive, but
    // it's the only way to give the caller a TRUTHFUL "what's still
    // wrong" count. If our repair logic accidentally introduced new
    // anomalies (or didn't actually fix the ones we thought we fixed),
    // this re-scan surfaces it as a count mismatch:
    //   expected_remaining = initial_anomalies_count - repaired_count
    //   actual_remaining   = anomalies_count (from this re-scan)
    // The caller's `on_progress` is reused so the host UI keeps
    // rendering progress for the second walk. `on_finding` is a
    // no-op closure here because the pre-repair stream already gave
    // the caller the per-finding detail and re-emitting would
    // double-count in the UI — but we DO buffer remaining findings
    // locally so `report.anomalies` reflects the post-repair truth
    // (consistent with `report.anomalies_count`).
    let mut post_report = AuditReport::default();
    let mut remaining: Vec<Anomaly> = Vec::new();
    audit_inner(
        fs,
        max_dirs_visited,
        max_entries_per_dir,
        &mut on_progress,
        &mut |a| {
            remaining.push(a.clone());
        },
        &mut post_report,
    )?;

    // Replace the live count + anomalies list with the post-repair
    // numbers. Keep `initial_anomalies_count` unchanged so the
    // caller can see the before-vs-after delta.
    report.anomalies = remaining;
    report.anomalies_count = post_report.anomalies_count;

    Ok(report)
}

/// Repair a `DuplicateDirentForDirInode` finding.
///
/// `dirents` is sorted (parent_ino asc, name asc). We keep
/// `dirents[0]` as the canonical edge and remove every entry in
/// `dirents[1..]` from its parent block. Each removal is a separate
/// journal commit so a crash mid-loop leaves a deterministic
/// partial-fix state (some duplicates gone, the rest still pending —
/// fsck on next mount finishes the job).
///
/// After the duplicates are gone we recompute the kept directory's
/// `i_links_count` from a fresh subdir count: ext4 link count for a
/// dir is `2 + (number of child subdirectories)` (2 = self via "." +
/// parent's dirent). Stale link counts caused by the multi-parent
/// state are corrected here so a subsequent audit returns clean.
fn repair_duplicate_dir_inode(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    dirents: &[(u32, String)],
    report: &mut AuditReport,
) -> Result<()> {
    if dirents.len() < 2 {
        // Defensive — detection only emits this variant when len > 1.
        return Ok(());
    }

    let has_ft = fs.sb.feature_incompat & features::Incompat::FILETYPE.bits() != 0;
    let bs = fs.sb.block_size();

    // Drop every duplicate edge except the first. Each iteration reads
    // the parent's dir blocks fresh so a previous removal in the same
    // parent (rare — needs two duplicates with the same parent) is
    // visible. `repaired_count` advances once per finding, not once
    // per alias removed — the caller's
    // `initial_anomalies_count - repaired_count` reconciliation
    // counts findings, so a 3-alias finding still represents one
    // repaired anomaly.
    let mut any_removed = false;
    for (parent_ino, name) in dirents.iter().skip(1) {
        let (parent_inode, _parent_raw) = fs.read_inode_verified(*parent_ino)?;
        if !parent_inode.is_dir() {
            // The parent itself isn't a directory anymore — bail on
            // this duplicate and let a later pass clean up.
            continue;
        }
        let mut buf = BlockBuffer::new(bs);
        let parent_blocks = parent_inode.size.div_ceil(bs as u64);
        let mut removed = false;
        for logical in 0..parent_blocks {
            let Some(phys) = fs.map_inode_logical(&parent_inode, logical)? else {
                continue;
            };
            let block = buf.get_mut(fs, phys)?;
            if !may_restamp(fs, *parent_ino, &parent_inode, logical, block) {
                // A block repair declined to fix. If the alias is in it,
                // leave the alias too rather than restamp the block.
                let here = DirBlockIter::new(block, has_ft)
                    .map_while(|e| e.ok())
                    .any(|e| e.name == name.as_bytes());
                if here {
                    break;
                }
                continue;
            }
            // dir_entry_tail occupies the last 12 bytes when
            // metadata_csum is on. Mirror apply_unlink's reservation
            // so removal doesn't scribble the tail.
            let reserved_tail = if fs.csum.enabled && dir::has_csum_tail(block) {
                12
            } else {
                0
            };
            if dir::remove_entry_from_block(block, name.as_bytes(), has_ft, reserved_tail)? {
                if fs.csum.enabled && reserved_tail == 12 {
                    fs.csum
                        .patch_dir_entry_tail(*parent_ino, parent_inode.generation, block);
                }
                removed = true;
                break;
            }
        }
        if !removed {
            // Detection saw the dirent but the on-disk parent doesn't
            // contain it now — racy concurrent mutation, or audit was
            // run with a partial cache. Skip rather than fail the
            // whole pass; the next audit will resurface or clear it.
            continue;
        }
        fs.commit_block_buffer(buf)?;
        any_removed = true;
    }
    if any_removed {
        report.repaired_count += 1;
    }

    // Recompute i_links_count for the surviving directory. Walking
    // children counts only proper subdirectories (not "." / "..") —
    // the canonical formula for a directory's nlink in ext4.
    let (kept_inode, mut kept_raw) = fs.read_inode_verified(ino)?;
    if !kept_inode.is_dir() {
        return Ok(());
    }
    let subdir_count = count_subdirs(fs, ino, &kept_inode, &kept_raw, has_ft, bs)?;
    let new_nlink: u16 = 2u16.saturating_add(subdir_count.min(u16::MAX as u32 - 2) as u16);
    kept_raw[0x1A..0x1C].copy_from_slice(&new_nlink.to_le_bytes());
    finalize_and_commit_inode(fs, ino, kept_inode.generation, &mut kept_raw)?;
    Ok(())
}

/// Walk `dir_inode`'s data blocks and count entries whose file_type is
/// Directory, excluding "." and "..". Used by repair to recompute
/// `i_links_count` from scratch after removing duplicate dirents.
fn count_subdirs(
    fs: &BorrowedFilesystem<'_>,
    dir_ino: u32,
    dir_inode: &Inode,
    dir_raw: &[u8],
    has_filetype: bool,
    block_size: u32,
) -> Result<u32> {
    let entries = collect_dir_entries(fs, dir_ino, dir_inode, dir_raw, has_filetype, block_size)?;
    let mut n = 0u32;
    for e in entries {
        if e.name == b"." || e.name == b".." {
            continue;
        }
        // Don't trust the dirent's `file_type` byte — that's exactly
        // what `BogusEntry` exists to detect. Verify the child
        // inode's mode bits before counting. Unreadable children and
        // mode mismatches are silently skipped: repair_duplicate_dir
        // _inode just needs the truthful current count, and a
        // BogusEntry repair (if one runs in the same pass) will fix
        // the dirent byte separately.
        if matches!(e.file_type, DirEntryType::Directory) {
            if let Ok((child_inode, _)) = fs.read_inode_verified(e.inode) {
                if child_inode.is_dir() {
                    n = n.saturating_add(1);
                }
            }
        }
    }
    Ok(n)
}

/// Repair a link-count mismatch by writing `observed` into
/// `i_links_count`. Stays narrow on purpose — anything that needs more
/// surgery (e.g. observed == 0 should trigger the dead-inode reaping
/// path, not a 0 link count) is left as a TODO and the audit still
/// reports the underlying anomaly.
fn repair_link_count(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    observed: u32,
    report: &mut AuditReport,
) -> Result<()> {
    // Safety net: don't write 0 into i_links_count. A 0 nlink is the
    // contract for "this inode is unreachable, reaper will dispose of
    // it" — the right fix in that case is unlink+free, not a count
    // patch. Leave the anomaly as-is and let a future repair pass
    // (with orphan-relink wired up) handle it.
    if observed == 0 || observed > u16::MAX as u32 {
        // TODO: hook into orphan recovery for observed==0; for now,
        // surface the mismatch unchanged.
        return Ok(());
    }
    let (inode, mut raw) = fs.read_inode_verified(ino)?;
    // A directory past MAX_LINKS is written as the DIR_NLINK "too many
    // to count" value, as e2fsck pass 4 does; without DIR_NLINK there is
    // no count to write.
    let count = if inode.is_dir() && observed > crate::fs::MAX_LINKS as u32 {
        if fs.sb.feature_ro_compat & crate::features::RoCompat::DIR_NLINK.bits() == 0 {
            return Ok(());
        }
        1u16
    } else {
        observed as u16
    };
    raw[0x1A..0x1C].copy_from_slice(&count.to_le_bytes());
    finalize_and_commit_inode(fs, ino, inode.generation, &mut raw)?;
    report.repaired_count += 1;
    Ok(())
}

/// Repair a `WrongDotDot` finding by rewriting the directory's ".."
/// dirent to point at `actual_parent`.
///
/// In ext4, a non-empty directory's ".." entry always lives in the
/// first data block (logical block 0) — the kernel writes it there at
/// directory creation time, immediately after the "." entry, and
/// nothing ever moves it. So we read just block 0, find the entry
/// with name "..", overwrite its 4-byte inode field, recompute the
/// per-block CRC tail (when metadata_csum is on), and commit through
/// the journal.
///
/// Out-of-scope cases that bail without bumping `repaired_count`:
/// - `dir_ino` is no longer a directory (raced delete during audit).
/// - Block 0 is unallocated (empty directory — ".." can't exist
///   without "."; treat as nothing-to-fix).
/// - The ".." entry isn't found in block 0 (corruption broader than
///   what this repair handles).
fn repair_wrong_dotdot(
    fs: &BorrowedFilesystem<'_>,
    dir_ino: u32,
    actual_parent: u32,
    report: &mut AuditReport,
) -> Result<()> {
    let (dir_inode, _raw) = fs.read_inode_verified(dir_ino)?;
    if !dir_inode.is_dir() {
        return Ok(());
    }
    let bs = fs.sb.block_size();
    let Some(phys) = fs.map_inode_logical(&dir_inode, 0)? else {
        return Ok(());
    };
    let mut buf = BlockBuffer::new(bs);
    let block = buf.get_mut(fs, phys)?;
    if !may_restamp(fs, dir_ino, &dir_inode, 0, block) {
        // Its checksum fails and repair declined to fix it: restamping it
        // here would launder whatever it holds (#344).
        return Ok(());
    }
    // An indexed directory's block 0 is its dx_root, whose checksum is the
    // dx_tail's and covers `..`. A kernel-grown root also ends in bytes
    // that look like a dirent tail (#233); stamping one there would
    // overwrite the index's own tail.
    let index = BorrowedFilesystem::is_htree_index_block(&dir_inode, 0, block);
    if index && block.get(29) != Some(&8) {
        return Ok(());
    }
    let reserved_tail = if !index && fs.csum.enabled && dir::has_csum_tail(block) {
        12
    } else {
        0
    };
    let usable_end = block.len().saturating_sub(reserved_tail);

    // Walk the dirent records in block 0. Same shape as the audit
    // walker uses, just inline so we can mutate in place.
    let mut off = 0usize;
    let mut found = false;
    while off + 8 <= usable_end {
        let rec_len = u16::from_le_bytes([block[off + 4], block[off + 5]]) as usize;
        if rec_len == 0 || off + rec_len > usable_end {
            break;
        }
        let name_len = block[off + 6] as usize;
        let name_start = off + 8;
        let name_end = name_start + name_len;
        if name_end <= off + rec_len && &block[name_start..name_end] == b".." {
            block[off..off + 4].copy_from_slice(&actual_parent.to_le_bytes());
            found = true;
            break;
        }
        off += rec_len;
    }
    if !found {
        return Ok(());
    }

    // Recompute the block's checksum: the index's for a dx_root, else the
    // dirent tail's when metadata_csum reserved one.
    if index {
        fs.csum
            .patch_dx_tail(dir_ino, dir_inode.generation, block, 32);
    } else if fs.csum.enabled && reserved_tail == 12 {
        fs.csum
            .patch_dir_entry_tail(dir_ino, dir_inode.generation, block);
    }

    fs.commit_block_buffer(buf)?;
    report.repaired_count += 1;
    Ok(())
}

/// Repair a `BogusEntry` finding by rewriting the parent dirent's
/// `file_type` byte to match the child inode's actual mode bits.
///
/// The audit emits this when a parent's dirent claims its child is a
/// directory (`file_type == 2`) but the child's inode mode bits say
/// otherwise. The on-disk fix in the common case is one byte: change
/// the dirent's `file_type` to whatever the child actually is (regular
/// file, symlink, etc.). Same dir-block CRC recompute pattern as
/// `repair_wrong_dotdot`.
///
/// Out-of-scope cases that bail without bumping `repaired_count`
/// (audit will resurface on next pass):
/// - The FILETYPE incompat feature is off (the byte at offset 7 is
///   the high half of `name_len` rather than `file_type`; rewriting
///   would be silent corruption).
/// - The parent isn't a directory anymore (raced with rmdir).
/// - The child reads back AS a directory (raced with the audit; not
///   bogus anymore).
/// - The child is unreadable (proper handling needs unlink + orphan
///   accounting; left for a follow-up).
/// - The child's mode bits are zero or otherwise nonsensical.
fn repair_bogus_entry(
    fs: &BorrowedFilesystem<'_>,
    parent_ino: u32,
    child_ino: u32,
    name: &[u8],
    report: &mut AuditReport,
) -> Result<()> {
    let has_ft = fs.sb.feature_incompat & features::Incompat::FILETYPE.bits() != 0;
    if !has_ft {
        return Ok(());
    }
    if name.is_empty() {
        // Defensive: detection always populates `name` for non-root
        // BogusEntry findings. An empty name would mean "first match
        // by inode," which is exactly the hardlink-ambiguity bug we
        // moved away from. Bail rather than risk patching the wrong
        // dirent.
        return Ok(());
    }

    let (parent_inode, _parent_raw) = fs.read_inode_verified(parent_ino)?;
    if !parent_inode.is_dir() {
        return Ok(());
    }

    // Read the child to determine its actual file_type. If it's
    // genuinely unreadable or genuinely a directory, bail.
    let child_filetype: DirEntryType = match fs.read_inode_verified(child_ino) {
        Ok((child_inode, _)) => match DirEntryType::from_mode(child_inode.mode) {
            DirEntryType::Directory | DirEntryType::Unknown => return Ok(()),
            t => t,
        },
        Err(_) => return Ok(()),
    };

    // Walk parent dir blocks to find the dirent matching BOTH
    // (inode == child_ino) AND (name == this finding's name). The
    // (parent, name) pair is the unique key for a dirent — matching
    // by inode alone misfires when the parent has multiple hardlinks
    // to the same inode.
    let bs = fs.sb.block_size();
    let parent_blocks = parent_inode.size.div_ceil(bs as u64);
    let mut buf = BlockBuffer::new(bs);
    let mut found = false;
    for logical in 0..parent_blocks {
        let Some(phys) = fs.map_inode_logical(&parent_inode, logical)? else {
            continue;
        };
        let block = buf.get_mut(fs, phys)?;
        let reserved_tail = if fs.csum.enabled && dir::has_csum_tail(block) {
            12
        } else {
            0
        };
        let usable_end = block.len().saturating_sub(reserved_tail);
        let mut off = 0usize;
        let mut hit_off: Option<usize> = None;
        while off + 8 <= usable_end {
            let cur_inode =
                u32::from_le_bytes([block[off], block[off + 1], block[off + 2], block[off + 3]]);
            let rec_len = u16::from_le_bytes([block[off + 4], block[off + 5]]) as usize;
            if rec_len == 0 || off + rec_len > usable_end {
                break;
            }
            // FILETYPE feature is on (we bailed otherwise above), so
            // byte 6 is the full name_len; byte 7 is file_type.
            // Bound name comparison to the current record (8 +
            // name_len <= rec_len) so a malformed dirent with
            // name_len > rec_len can't read into the next record and
            // patch the wrong file_type byte.
            let name_len = block[off + 6] as usize;
            if cur_inode == child_ino
                && 8 + name_len <= rec_len
                && off + 8 + name_len <= usable_end
                && &block[off + 8..off + 8 + name_len] == name
            {
                hit_off = Some(off);
                break;
            }
            off += rec_len;
        }
        if let Some(off) = hit_off {
            if !may_restamp(fs, parent_ino, &parent_inode, logical, block) {
                // Its checksum fails and repair declined to fix it (#344).
                return Ok(());
            }
            block[off + 7] = child_filetype as u8;
            if fs.csum.enabled && reserved_tail == 12 {
                fs.csum
                    .patch_dir_entry_tail(parent_ino, parent_inode.generation, block);
            }
            found = true;
            break;
        }
    }

    if found {
        fs.commit_block_buffer(buf)?;
        report.repaired_count += 1;
    }
    Ok(())
}

/// Repair a `DirBlockChecksumMismatch` finding, as e2fsck does for a block
/// that "passes checks but fails checksum": recompute the dirent tail's
/// checksum over the block as it stands.
///
/// Only a linear block that passes the structural checks. A block that
/// does not is one e2fsck salvages entry by entry, and an htree index is
/// one it rebuilds; neither is done here, so both stay reported, and every
/// other repair refuses to restamp them (`may_restamp`).
fn repair_dir_block_checksum(
    fs: &BorrowedFilesystem<'_>,
    dir_ino: u32,
    logical: u64,
    htree: bool,
    report: &mut AuditReport,
) -> Result<()> {
    if htree {
        return Ok(());
    }
    let (dir_inode, _raw) = fs.read_inode_verified(dir_ino)?;
    if !dir_inode.is_dir() {
        return Ok(());
    }
    let Some(phys) = fs.map_inode_logical(&dir_inode, logical)? else {
        return Ok(());
    };
    let has_ft = fs.sb.feature_incompat & features::Incompat::FILETYPE.bits() != 0;
    let mut buf = BlockBuffer::new(fs.sb.block_size());
    let block = buf.get_mut(fs, phys)?;
    if dir_block_checksum(fs, dir_ino, &dir_inode, logical, block)
        != (DirBlockChecksum::Mismatch { htree: false })
        || !dir_block_passes_checks(block, has_ft)
    {
        return Ok(());
    }
    fs.csum
        .patch_dir_entry_tail(dir_ino, dir_inode.generation, block);
    fs.commit_block_buffer(buf)?;
    report.repaired_count += 1;
    Ok(())
}

/// Repair a `BlockGroupFreeCountDrift` finding by patching the
/// descriptor's free-block / free-inode counters to match the bitmap
/// reality. Reuses `BorrowedFilesystem::patch_bgd_counters` (the same path the
/// allocator already uses for live counter updates), which handles
/// the lo+hi 64-bit fields and recomputes the GD checksum when
/// `metadata_csum` is on.
fn repair_block_group_free_counts(
    fs: &BorrowedFilesystem<'_>,
    group_index: u32,
    stored_blocks: u32,
    observed_blocks: u32,
    stored_inodes: u32,
    observed_inodes: u32,
    report: &mut AuditReport,
) -> Result<()> {
    let block_delta = (observed_blocks as i64) - (stored_blocks as i64);
    let inode_delta = (observed_inodes as i64) - (stored_inodes as i64);
    if block_delta == 0 && inode_delta == 0 {
        // Nothing to do; raced with another writer or audit was wrong.
        return Ok(());
    }
    if block_delta < i32::MIN as i64
        || block_delta > i32::MAX as i64
        || inode_delta < i32::MIN as i64
        || inode_delta > i32::MAX as i64
    {
        // Drift larger than i32 in a single group is implausible (a
        // group's blocks_per_group is bounded by 8 * block_size, which
        // tops out around 32k for 4 KiB blocks). Bail rather than
        // truncate.
        return Ok(());
    }
    fs.patch_bgd_counters(
        group_index as usize,
        block_delta as i32,
        inode_delta as i32,
        0,
    )?;
    report.repaired_count += 1;
    Ok(())
}

/// Repair a `SuperblockFreeCountDrift` finding by patching the
/// superblock totals. Reuses `BorrowedFilesystem::patch_sb_counters` so the SB
/// checksum is recomputed on metadata_csum images.
fn repair_superblock_free_counts(
    fs: &BorrowedFilesystem<'_>,
    stored_blocks: u64,
    observed_blocks: u64,
    stored_inodes: u32,
    observed_inodes: u32,
    report: &mut AuditReport,
) -> Result<()> {
    let block_delta = (observed_blocks as i64) - (stored_blocks as i64);
    let inode_delta = (observed_inodes as i64) - (stored_inodes as i64);
    if block_delta == 0 && inode_delta == 0 {
        return Ok(());
    }
    if inode_delta < i32::MIN as i64 || inode_delta > i32::MAX as i64 {
        return Ok(());
    }
    fs.patch_sb_counters(block_delta, inode_delta as i32)?;
    report.repaired_count += 1;
    Ok(())
}

/// Recompute the inode's CRC32C (when enabled) and commit the inode
/// back through the journal writer. Inode-only mutations get a single
/// journal txn — matches how `commit_inode_write` does chmod / chown.
fn finalize_and_commit_inode(
    fs: &BorrowedFilesystem<'_>,
    ino: u32,
    generation: u32,
    raw: &mut [u8],
) -> Result<()> {
    if fs.csum.enabled {
        fs.csum.patch_inode_checksum(ino, generation, raw);
    }
    let mut buf = BlockBuffer::new(fs.sb.block_size());
    fs.buffer_write_inode(&mut buf, ino, raw)?;
    fs.commit_block_buffer(buf)
}

impl BorrowedFilesystem<'_> {
    /// Run an ext4 audit tool-style read-only audit.
    ///
    /// Walks from root, counts how many directory entries reference
    /// each inode, and compares that against each inode's
    /// `i_links_count`. Returns an [`AuditReport`] — empty
    /// `anomalies` means every invariant we check held.
    ///
    /// The pass is bounded: never visits more than
    /// `max_dirs_visited` directories and never scans more than
    /// `max_entries_per_dir` entries within a single directory.
    /// Pass `u32::MAX` for an unbounded pass.
    pub fn audit(&self, max_dirs_visited: u32, max_entries_per_dir: u32) -> Result<AuditReport> {
        audit(self, max_dirs_visited, max_entries_per_dir)
    }

    /// Audit + repair convenience wrapper. See [`audit_with_repair`]
    /// for semantics. No-op on read-only mounts when `repair == true`
    /// (returns `Error::ReadOnly`).
    pub fn audit_repair(
        &self,
        max_dirs_visited: u32,
        max_entries_per_dir: u32,
        repair: bool,
    ) -> Result<AuditReport> {
        audit_with_repair(
            self,
            max_dirs_visited,
            max_entries_per_dir,
            |_, _, _| {},
            |_| {},
            repair,
        )
    }
}

impl Filesystem {
    /// See [`BorrowedFilesystem::audit`].
    pub fn audit(&self, max_dirs_visited: u32, max_entries_per_dir: u32) -> Result<AuditReport> {
        BorrowedFilesystem::audit(self, max_dirs_visited, max_entries_per_dir)
    }

    /// See [`BorrowedFilesystem::audit_repair`].
    pub fn audit_repair(
        &self,
        max_dirs_visited: u32,
        max_entries_per_dir: u32,
        repair: bool,
    ) -> Result<AuditReport> {
        BorrowedFilesystem::audit_repair(self, max_dirs_visited, max_entries_per_dir, repair)
    }
}

#[cfg(test)]
mod extent_block_tests {
    use super::extent_block_is_sound;

    /// A 2 KiB extent block of `depth` holding `entries`, each `(logical, length)`.
    fn block(depth: u16, entries: &[(u32, u16)]) -> Vec<u8> {
        let mut b = vec![0u8; 2048];
        b[..2].copy_from_slice(&0xF30Au16.to_le_bytes());
        b[2..4].copy_from_slice(&(entries.len() as u16).to_le_bytes());
        b[4..6].copy_from_slice(&169u16.to_le_bytes());
        b[6..8].copy_from_slice(&depth.to_le_bytes());
        for (i, (logical, length)) in entries.iter().enumerate() {
            let at = 12 * (1 + i);
            b[at..at + 4].copy_from_slice(&logical.to_le_bytes());
            b[at + 4..at + 6].copy_from_slice(&length.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_leaf_with_ordered_entries_that_do_not_overlap_is_sound() {
        assert!(extent_block_is_sound(
            &block(0, &[(0, 4), (4, 1), (9, 2)]),
            2048,
            0
        ));
    }

    #[test]
    fn a_leaf_whose_extents_overlap_or_are_empty_is_not() {
        assert!(!extent_block_is_sound(
            &block(0, &[(0, 5), (4, 1)]),
            2048,
            0
        ));
        assert!(!extent_block_is_sound(&block(0, &[(0, 0)]), 2048, 0));
        // An uninitialised extent counts by the length past 32768.
        assert!(extent_block_is_sound(
            &block(0, &[(0, 32768 + 4), (4, 1)]),
            2048,
            0
        ));
        assert!(!extent_block_is_sound(
            &block(0, &[(0, 32768 + 5), (4, 1)]),
            2048,
            0
        ));
    }

    #[test]
    fn a_block_whose_depth_is_not_the_one_its_parent_says_is_not_sound() {
        assert!(extent_block_is_sound(&block(1, &[(0, 1)]), 2048, 1));
        assert!(!extent_block_is_sound(&block(1, &[(0, 1)]), 2048, 0));
        assert!(!extent_block_is_sound(&block(0, &[(0, 1)]), 2048, 1));
    }

    #[test]
    fn a_file_that_cannot_be_repaired_is_skipped_and_named_and_the_rest_go_on() {
        use super::{repair_extent_findings, Anomaly, AuditReport};
        let findings: Vec<Anomaly> = [(5, 50), (6, 60), (5, 51), (7, 70)]
            .into_iter()
            .map(|(ino, block)| Anomaly::ExtentBlockChecksumMisplaced { ino, block })
            .collect();
        let mut report = AuditReport::default();
        let mut tried = Vec::new();
        let mut skipped = Vec::new();
        let mut on_skipped = |ino: u32, block: u64, why: &crate::error::Error| {
            skipped.push((ino, block, why.to_string()));
        };
        repair_extent_findings(
            &findings,
            &mut report,
            &mut on_skipped,
            |ino, block, report| {
                tried.push((ino, block));
                if ino == 6 {
                    return Err(crate::error::Error::Corrupt("the inode does not verify"));
                }
                report.repaired_count += 1;
                Ok(())
            },
        );
        assert_eq!(tried, [(5, 50), (6, 60), (5, 51), (7, 70)]);
        assert_eq!(report.repaired_count, 3);
        assert_eq!(skipped.len(), 1);
        assert_eq!((skipped[0].0, skipped[0].1), (6, 60));
        assert!(skipped[0].2.contains("does not verify"));
    }
}
