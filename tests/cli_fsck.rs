//! `fsck.ext4`'s verdicts and fsck(8) exit statuses, on images our own
//! `mkfs.ext4` makes and the tests fork and damage: clean (0), a wrong free-blocks
//! count in a group descriptor found (4) and repaired (1, then 0), an
//! image that cannot be opened (8), and a wrong command line (16). A
//! destroyed root-directory extent header is found (4), and a repair pass
//! leaves it standing (4), because the audit reports a directory it cannot
//! read rather than skipping it (#445).
//!
//! What e2fsck makes of the same images is tests/cli_fsck_oracle.rs.

use crate::cli_support;

use cli_support::*;

fn fresh(tag: &str) -> String {
    static BASE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let base = BASE.get_or_init(|| {
        // The seed must outlive the test that first creates it.
        let path = fs_ext4_test_support::process_temp_dir()
            .join(format!("fsck-base-{}.img", std::process::id()));
        ok(tool("mkfs.ext4")
            .args(["-q", "--size", "32M", "--text"])
            .arg(&path));
        path
    });
    let img = image_path(tag);
    fs_ext4_test_support::copy_file_sparse(base, &img).expect("fork the fsck seed");
    img
}

fn fsck(args: &[&str]) -> (Option<i32>, String) {
    let out = tool("fsck.ext4")
        .args(args)
        .output()
        .expect("spawn fsck.ext4");
    (out.status.code(), stdout(&out))
}

#[test]
fn a_fresh_image_is_clean_and_status_0() {
    let img = fresh("clean");
    let (code, json) = fsck(&[&img]);
    assert_eq!(code, Some(0), "{json}");
    assert_eq!(json_field(&json, "clean"), "true");
    assert_eq!(json_field(&json, "mode"), "check");
    assert_eq!(json_field(&json, "found"), "0");
    assert_eq!(json_field(&json, "exit"), "0");
    let (code, text) = fsck(&["--text", "-fn", &img]);
    assert_eq!(code, Some(0));
    assert!(text.contains(": clean ("), "{text}");
}

#[test]
fn a_wrong_group_free_count_is_found_then_repaired_then_clean() {
    let img = fresh("drift");
    corrupt_group_free_blocks(&img, 7);
    let before = fs_ext4_test_support::snapshot_file(&img).unwrap();

    let (code, json) = fsck(&["-n", &img]);
    assert_eq!(code, Some(4), "{json}");
    assert_eq!(json_field(&json, "clean"), "false");
    assert!(
        json.contains("\"kind\": \"group_free_count_drift\""),
        "{json}"
    );
    assert!(
        fs_ext4_test_support::first_different_offset(&img, &before)
            .unwrap()
            .is_none(),
        "-n changed the image"
    );

    let (code, json) = fsck(&["-y", &img]);
    assert_eq!(code, Some(1), "{json}");
    assert_eq!(json_field(&json, "mode"), "repair");
    assert_eq!(json_field(&json, "remaining"), "0");

    let (code, json) = fsck(&[&img]);
    assert_eq!(code, Some(0), "a second run after the repair: {json}");
}

#[test]
fn preen_repairs_as_yes_does() {
    for flag in ["-p", "-a"] {
        let img = fresh("preen");
        corrupt_group_free_blocks(&img, 3);
        let (code, json) = fsck(&[flag, &img]);
        assert_eq!(code, Some(1), "{flag}: {json}");
        assert_eq!(fsck(&[&img]).0, Some(0), "{flag}");
    }
}

#[test]
fn every_verb_on_a_destroyed_root_fails_with_a_structured_error() {
    let img = fresh("rootless");
    destroy_root_extent_header(&img);
    // No panic and no partial garbage: status 1, a JSON error on stderr,
    // nothing on stdout. (fsck.ext4's own verdict on this image is the
    // next test.)
    for verb in [
        vec!["ls", "/"],
        vec!["read", "/x"],
        vec!["ls", "/lost+found"],
    ] {
        let mut args = vec![img.as_str()];
        args.extend(&verb);
        let out = tool("fs.ext4").args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{verb:?}: {}", stderr(&out));
        assert!(out.stdout.is_empty(), "{verb:?}: {}", stdout(&out));
        assert!(
            stderr(&out).starts_with("{\"error\": "),
            "{verb:?}: {}",
            stderr(&out)
        );
    }
}

#[test]
fn an_image_that_cannot_be_opened_is_status_8() {
    let missing = image_path("never-made");
    let out = tool("fsck.ext4").arg(&missing).output().unwrap();
    assert_eq!(out.status.code(), Some(8));
    assert!(out.stdout.is_empty());
    assert!(stderr(&out).contains("\"code\": 8"), "{}", stderr(&out));

    let img = fresh("truncated");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&img)
        .unwrap()
        .set_len(2048)
        .unwrap();
    let out = tool("fsck.ext4").arg(&img).output().unwrap();
    assert_eq!(out.status.code(), Some(8), "{}", stderr(&out));
    assert!(out.stdout.is_empty());
}

#[test]
fn a_wrong_command_line_is_status_16() {
    let img = fresh("usage");
    for args in [
        vec!["-n", "-y", img.as_str()],
        vec!["--bogus", img.as_str()],
        vec![],
    ] {
        let out = tool("fsck.ext4").args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(16), "{args:?}: {}", stderr(&out));
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

/// A target is opened by its bytes, not by a lossy rendering of them: a
/// name that is not UTF-8 must not open the file whose name is its
/// replacement-character spelling, read-only or read-write.
#[test]
fn a_target_that_is_not_utf8_is_opened_by_its_own_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let dir = image_path("non-utf8-dir");
    std::fs::create_dir_all(&dir).unwrap();
    let decoy = std::path::Path::new(&dir).join("img\u{FFFD}");
    std::fs::rename(fresh("decoy"), &decoy).unwrap();
    let target = std::path::Path::new(&dir).join(std::ffi::OsStr::from_bytes(b"img\xff"));
    for (name, args) in [("fs.ext4", ["info"]), ("fsck.ext4", ["-y"])] {
        let mut cmd = tool(name);
        cmd.arg(&target).args(args);
        let out = cmd.output().expect("spawn");
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{cmd:?} opened the decoy {decoy:?}\nstdout:\n{}",
            stdout(&out)
        );
    }
}

#[test]
fn a_destroyed_root_is_found_and_left_uncorrected() {
    let img = fresh("rootless_fsck");
    destroy_root_extent_header(&img);
    let (code, json) = fsck(&["-n", &img]);
    assert_eq!(code, Some(4), "{json}");
    assert_eq!(json_field(&json, "clean"), "false");
    assert!(
        json.contains("\"kind\": \"unreadable_directory\""),
        "{json}"
    );
    // Nothing a repair pass may do for it: still status 4.
    let (code, json) = fsck(&["-y", &img]);
    assert_eq!(code, Some(4), "{json}");
}

/// A file whose root says its tree is deeper than it is: its block cannot be repaired.
/// Both it and the sound file beside it carry their checksum in the old place.
#[test]
fn a_block_that_cannot_be_repaired_is_named_and_the_rest_are_repaired() {
    use fs_ext4::block_io::{BlockDevice, FileDevice};
    use fs_ext4::checksum::linux_crc32c;
    use fs_ext4::Filesystem;
    use std::sync::Arc;

    let img = image_path("skipped");
    ok(tool("mkfs.ext4").args(["-q", "-b", "2048", "--size", "32M", "--text", &img]));
    let open = || {
        let dev = Arc::new(FileDevice::open_rw(&img).unwrap());
        Filesystem::mount(dev as Arc<dyn BlockDevice>).unwrap()
    };
    let fs = open();
    let mut files = Vec::new();
    for name in ["/sound", "/deep"] {
        let ino = fs.apply_create(name, 0o644).unwrap();
        for n in 0..6 {
            fs.apply_pwrite(name, n * 4 * 2048, &[b'a'; 100]).unwrap();
        }
        files.push(ino);
    }
    fs.finish().unwrap();
    let fs = open();
    let mut blocks = Vec::new();
    for &ino in &files {
        let (inode, _) = fs.read_inode_verified(ino).unwrap();
        let nodes =
            fs_ext4::extent::collect_all_with_nodes(&inode.block, fs.dev.as_ref(), 2048).unwrap();
        let block = nodes.1[0];
        let mut bytes = vec![0; 2048];
        fs.dev.read_at(block * 2048, &mut bytes).unwrap();
        let slots = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        bytes[12 + 12 * slots..].fill(0);
        let sum = [
            &ino.to_le_bytes()[..],
            &inode.generation.to_le_bytes(),
            &bytes[..2044],
        ]
        .iter()
        .fold(fs.csum.seed, |c, part| linux_crc32c(c, part));
        bytes[2044..].copy_from_slice(&sum.to_le_bytes());
        fs.dev.write_at(block * 2048, &bytes).unwrap();
        blocks.push(block);
    }
    let deep = files[1];
    let (inode, mut raw) = fs.read_inode_verified(deep).unwrap();
    raw[0x28 + 6..0x28 + 8].copy_from_slice(&3u16.to_le_bytes());
    let sum = fs.csum.compute_inode_checksum(deep, inode.generation, &raw);
    let (lo, hi) = sum.unwrap();
    raw[0x7c..0x7e].copy_from_slice(&lo.to_le_bytes());
    raw[0x82..0x84].copy_from_slice(&hi.to_le_bytes());
    fs.write_inode_raw(deep, &raw).unwrap();
    drop(fs);

    let (code, json) = fsck(&["-y", &img]);
    assert_eq!(code, Some(4), "{json}");
    assert_eq!(json_field(&json, "mode"), "repair");
    assert_eq!(json_field(&json, "repaired"), "1", "{json}");
    let skipped = &json[json.find("\"skipped\"").expect("skipped")..];
    let skipped = &skipped[..skipped.find(']').expect("a list")];
    assert!(skipped.contains(&format!("\"inode\": {deep},")), "{json}");
    assert!(
        skipped.contains(&format!("\"block\": {},", blocks[1])),
        "{json}"
    );
    assert!(skipped.contains("\"reason\": \"I/O error"), "{json}");
    assert_eq!(skipped.matches("\"inode\"").count(), 1, "{json}");
}
