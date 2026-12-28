//! POSIX ACL decoder for ext4's compact on-disk ACL format.
//!
//! ext4 stores ACLs in xattrs under `system.posix_acl_access` and
//! `system.posix_acl_default`. The value is NOT the generic POSIX ACL xattr
//! format — the kernel packs it into a compact ext4-specific layout (version 1)
//! when storing and expands back to POSIX format on getxattr. When we read the
//! xattr value directly from disk we see the compact form.
//!
//! The kernel.org format documentation does not describe this layout. It
//! is established by the oracles: the kernel reads back, with `getfacl`,
//! ACLs this crate wrote (tests/kernel_readback.rs), and this crate reads
//! the ACLs the kernel set on the fixtures (test-disks/ext4-acl.img).
//!
//! Layout (all little-endian):
//!   u32 version = 0x0001 (EXT4_ACL_VERSION)
//!   Then entries back-to-back:
//!     short entry { u16 tag; u16 perm; }          (4 bytes)
//!     full entry  { u16 tag; u16 perm; u32 id; }  (8 bytes)
//!
//! Short form (no id) is used for USER_OBJ, GROUP_OBJ, MASK, OTHER.
//! Full form (with id) is used for USER and GROUP entries.

use crate::block_io::BlockDevice;
use crate::error::{Error, Result};
use crate::inode::Inode;
use crate::xattr;

pub const EXT4_ACL_VERSION: u32 = 0x0001;

/// Which ACL we're reading. ext4 stores access ACL under
/// `system.posix_acl_access`; the default ACL (inherited by new children in
/// a directory) is under `system.posix_acl_default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AclKind {
    Access,
    Default,
}

impl AclKind {
    pub fn xattr_name(self) -> &'static str {
        match self {
            AclKind::Access => "system.posix_acl_access",
            AclKind::Default => "system.posix_acl_default",
        }
    }
}

/// POSIX ACL entry tag. Values match `<linux/posix_acl.h>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum AclTag {
    UserObj = 0x01,
    User = 0x02,
    GroupObj = 0x04,
    Group = 0x08,
    Mask = 0x10,
    Other = 0x20,
}

impl AclTag {
    pub fn from_u16(v: u16) -> Option<Self> {
        match v {
            0x01 => Some(AclTag::UserObj),
            0x02 => Some(AclTag::User),
            0x04 => Some(AclTag::GroupObj),
            0x08 => Some(AclTag::Group),
            0x10 => Some(AclTag::Mask),
            0x20 => Some(AclTag::Other),
            _ => None,
        }
    }

    /// True when this tag's entry carries an id (USER or GROUP).
    pub fn has_id(self) -> bool {
        matches!(self, AclTag::User | AclTag::Group)
    }
}

pub const ACL_READ: u16 = 4;
pub const ACL_WRITE: u16 = 2;
pub const ACL_EXECUTE: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclEntry {
    pub tag: AclTag,
    /// Permission bits: bit 0=execute, bit 1=write, bit 2=read.
    pub perm: u16,
    /// uid for `User`, gid for `Group`, otherwise `None`.
    pub id: Option<u32>,
}

/// Parse an ext4 compact ACL xattr value into a list of entries.
pub fn decode(buf: &[u8]) -> Result<Vec<AclEntry>> {
    if buf.len() < 4 {
        return Err(Error::Corrupt("acl too short for version header"));
    }
    let version = u32::from_le_bytes(buf[0..4].try_into().unwrap());
    if version != EXT4_ACL_VERSION {
        return Err(Error::Corrupt("acl version mismatch"));
    }

    let mut entries = Vec::new();
    let mut pos = 4;
    while pos < buf.len() {
        if pos + 4 > buf.len() {
            return Err(Error::Corrupt("acl entry truncated"));
        }
        let e_tag = u16::from_le_bytes(buf[pos..pos + 2].try_into().unwrap());
        let e_perm = u16::from_le_bytes(buf[pos + 2..pos + 4].try_into().unwrap());
        let tag = AclTag::from_u16(e_tag).ok_or(Error::Corrupt("acl entry has unknown tag"))?;

        let (id, size) = if tag.has_id() {
            if pos + 8 > buf.len() {
                return Err(Error::Corrupt("acl full entry truncated"));
            }
            let e_id = u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().unwrap());
            (Some(e_id), 8)
        } else {
            (None, 4)
        };

        entries.push(AclEntry {
            tag,
            perm: e_perm,
            id,
        });
        pos += size;
    }
    Ok(entries)
}

/// Read the ACL attached to an inode via xattr lookup + decode.
///
/// Returns `Ok(None)` when the xattr is absent (inode has no ACL of that kind);
/// `Ok(Some(entries))` when present. Errors propagate from the xattr layer or
/// from decoding an ill-formed ACL value.
pub fn read(
    dev: &dyn BlockDevice,
    inode: &Inode,
    inode_raw: &[u8],
    inode_size: u16,
    block_size: u32,
    kind: AclKind,
) -> Result<Option<Vec<AclEntry>>> {
    let value = xattr::get(
        dev,
        inode,
        inode_raw,
        inode_size,
        block_size,
        kind.xattr_name(),
    )?;
    match value {
        Some(bytes) => Ok(Some(decode(&bytes)?)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le32(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }
    fn le16(v: u16) -> [u8; 2] {
        v.to_le_bytes()
    }

    /// Build a minimal valid ACL blob in ext4 compact format.
    fn build(entries: &[(u16, u16, Option<u32>)]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&le32(EXT4_ACL_VERSION));
        for (tag, perm, id) in entries {
            v.extend_from_slice(&le16(*tag));
            v.extend_from_slice(&le16(*perm));
            if let Some(id) = id {
                v.extend_from_slice(&le32(*id));
            }
        }
        v
    }

    #[test]
    fn decodes_minimal_acl() {
        // Standard mode-mapped acl: USER_OBJ(rwx), GROUP_OBJ(r-x), OTHER(r--)
        let buf = build(&[(0x01, 7, None), (0x04, 5, None), (0x20, 4, None)]);
        let entries = decode(&buf).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0],
            AclEntry {
                tag: AclTag::UserObj,
                perm: 7,
                id: None
            }
        );
        assert_eq!(
            entries[1],
            AclEntry {
                tag: AclTag::GroupObj,
                perm: 5,
                id: None
            }
        );
        assert_eq!(
            entries[2],
            AclEntry {
                tag: AclTag::Other,
                perm: 4,
                id: None
            }
        );
    }

    #[test]
    fn decodes_named_user_and_group() {
        let buf = build(&[
            (0x01, 7, None),       // USER_OBJ rwx
            (0x02, 6, Some(1000)), // named USER uid=1000 rw-
            (0x04, 5, None),       // GROUP_OBJ r-x
            (0x08, 4, Some(2000)), // named GROUP gid=2000 r--
            (0x10, 7, None),       // MASK rwx
            (0x20, 0, None),       // OTHER ---
        ]);
        let entries = decode(&buf).unwrap();
        assert_eq!(entries.len(), 6);
        assert_eq!(
            entries[1],
            AclEntry {
                tag: AclTag::User,
                perm: 6,
                id: Some(1000)
            }
        );
        assert_eq!(
            entries[3],
            AclEntry {
                tag: AclTag::Group,
                perm: 4,
                id: Some(2000)
            }
        );
        assert_eq!(
            entries[4],
            AclEntry {
                tag: AclTag::Mask,
                perm: 7,
                id: None
            }
        );
    }

    #[test]
    fn rejects_wrong_version() {
        let mut buf = build(&[(0x01, 7, None)]);
        buf[0] = 0x02; // bump version
        assert!(decode(&buf).is_err());
    }

    #[test]
    fn rejects_unknown_tag() {
        let buf = build(&[(0x99, 7, None)]);
        assert!(decode(&buf).is_err());
    }

    #[test]
    fn rejects_truncated_header() {
        assert!(decode(&[0x01, 0x00]).is_err());
    }

    #[test]
    fn rejects_truncated_full_entry() {
        // USER entry needs 8 bytes but only 4 provided after version
        let mut v = Vec::new();
        v.extend_from_slice(&le32(EXT4_ACL_VERSION));
        v.extend_from_slice(&le16(0x02)); // USER
        v.extend_from_slice(&le16(7));
        // missing 4-byte id
        assert!(decode(&v).is_err());
    }

    #[test]
    fn xattr_names_correct() {
        assert_eq!(AclKind::Access.xattr_name(), "system.posix_acl_access");
        assert_eq!(AclKind::Default.xattr_name(), "system.posix_acl_default");
    }

    #[test]
    fn tag_has_id_matches_spec() {
        assert!(AclTag::User.has_id());
        assert!(AclTag::Group.has_id());
        assert!(!AclTag::UserObj.has_id());
        assert!(!AclTag::GroupObj.has_id());
        assert!(!AclTag::Mask.has_id());
        assert!(!AclTag::Other.has_id());
    }

    /// A device nothing is read from: these inodes have no external block.
    struct NoDev;

    impl BlockDevice for NoDev {
        fn read_at(&self, _: u64, _: &mut [u8]) -> Result<()> {
            unreachable!("no external attribute block")
        }
        fn write_at(&self, _: u64, _: &[u8]) -> Result<()> {
            unreachable!()
        }
        fn size_bytes(&self) -> u64 {
            0
        }
    }

    /// A crafted inode whose in-inode xattr region carries `value` under the
    /// access ACL name.
    fn inode_with_acl_value(value: &[u8]) -> (Inode, Vec<u8>) {
        let mut raw = vec![0u8; 256];
        raw[0x00..0x02].copy_from_slice(&0o100_644u16.to_le_bytes());
        raw[0x80..0x82].copy_from_slice(&32u16.to_le_bytes());
        crate::xattr::plan_set_in_inode_region(
            &mut raw[160..],
            AclKind::Access.xattr_name(),
            value,
        )
        .expect("fixture xattr");
        let inode = Inode::parse(&raw).expect("fixture inode");
        (inode, raw)
    }

    #[test]
    fn rejects_every_truncated_entry_boundary() {
        // Short entry: one to three bytes after the version header.
        for cut in 5..8 {
            let buf = build(&[(0x01, 7, None)]);
            assert!(
                decode(&buf[..cut.min(buf.len())]).is_err() || cut >= buf.len(),
                "short entry cut at {cut} was accepted"
            );
            let mut v = Vec::new();
            v.extend_from_slice(&le32(EXT4_ACL_VERSION));
            v.extend_from_slice(&le16(0x01));
            v.extend_from_slice(&le16(7));
            assert!(decode(&v[..cut.min(v.len())]).is_err() || cut >= v.len());
        }
        // Full entry: four bytes present, id cut to one to three bytes.
        for extra in 1..4usize {
            let mut v = Vec::new();
            v.extend_from_slice(&le32(EXT4_ACL_VERSION));
            v.extend_from_slice(&le16(0x02));
            v.extend_from_slice(&le16(6));
            v.extend_from_slice(&[0u8; 4][..extra]);
            assert!(
                decode(&v).is_err(),
                "full entry with {extra} id bytes was accepted"
            );
        }
    }

    #[test]
    fn crafted_inode_with_malformed_acl_xattr_is_refused_without_panic() {
        let good = build(&[(0x01, 7, None), (0x04, 5, None), (0x20, 4, None)]);
        let (inode, raw) = inode_with_acl_value(&good);
        assert_eq!(
            decode(&good).unwrap(),
            read(&NoDev, &inode, &raw, 256, 4096, AclKind::Access)
                .unwrap()
                .unwrap()
        );

        for (label, bad) in [
            ("short header", vec![0x01, 0x00]),
            (
                "wrong version",
                [&2u32.to_le_bytes()[..], &good[4..]].concat(),
            ),
            ("unknown tag", build(&[(0x99, 7, None)])),
            ("truncated full entry", {
                let mut v = Vec::new();
                v.extend_from_slice(&le32(EXT4_ACL_VERSION));
                v.extend_from_slice(&le16(0x02));
                v.extend_from_slice(&le16(6));
                v.extend_from_slice(&[1, 2, 3]);
                v
            }),
        ] {
            let (inode, raw) = inode_with_acl_value(&bad);
            match read(&NoDev, &inode, &raw, 256, 4096, AclKind::Access) {
                Err(Error::Corrupt(_)) => {}
                other => panic!("{label}: expected Corrupt, got {other:?}"),
            }
        }

        // Entry size metadata larger than the whole xattr region is refused
        // by the xattr bounds check before the ACL decoder sees it.
        let (mut inode, mut raw) = inode_with_acl_value(&good);
        raw[160 + 4 + 8..160 + 4 + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        inode.file_acl = 0;
        match read(&NoDev, &inode, &raw, 256, 4096, AclKind::Access) {
            Err(Error::Corrupt(_)) => {}
            other => panic!("oversized entry value_size: expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn arbitrary_acl_bytes_never_panic() {
        let mut state = 0x8080_8080_AC1F_A000u64;
        for len in 0..96usize {
            for _ in 0..8 {
                let mut buf = vec![0u8; len];
                for b in buf.iter_mut() {
                    state ^= state >> 12;
                    state ^= state << 25;
                    state ^= state >> 27;
                    *b = (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8;
                }
                if len >= 4 {
                    buf[..4].copy_from_slice(&le32(EXT4_ACL_VERSION));
                }
                let _ = decode(&buf);
            }
        }
    }
}
