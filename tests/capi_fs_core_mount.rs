//! The two `fs_core` mount entry points: `fs_ext4_mount_with_fs_core_device`
//! and its `_lazy` twin share one body and differ only in whether the
//! journal is replayed before the mount returns (#333). These pin that each
//! entry point refuses a null handle, mounts a real volume, and reaches its
//! own mount variant -- the one thing the shared body could get backwards.
//!
//! The volume is formatted into a scratch image, so this needs no fixture
//! and no VM.

use fs_ext4::block_io::FileDevice;
use fs_ext4::capi::*;
use std::ffi::CStr;
use std::sync::Arc;

use crate::image_device::ImageDev;

const VOL: u64 = 16 * 1024 * 1024;
/// POSIX `EINVAL`, the same on every platform this builds for.
const EINVAL: i32 = 22;

/// The volume, on disk, handed over as an `FsCoreDevice` through the
/// library's own file device. The caller keeps `image` for as long as the
/// handle is open.
fn handle(image: &ImageDev) -> *mut fs_core::ffi::FsCoreDevice {
    let device = FileDevice::open_path_rw(image.path()).expect("open the scratch image");
    fs_core::ffi::FsCoreDevice::into_handle(Arc::new(device))
}

fn formatted() -> Arc<ImageDev> {
    let dev = ImageDev::new("capi-fs-core-mount", VOL);
    fs_ext4::mkfs::format_filesystem(dev.as_ref(), Some("fscore"), None, VOL, 4096)
        .expect("format");
    dev
}

fn last_error() -> String {
    unsafe { CStr::from_ptr(fs_ext4_last_error()) }
        .to_string_lossy()
        .into_owned()
}

type MountFn = unsafe extern "C" fn(*mut fs_core::ffi::FsCoreDevice) -> *mut fs_ext4_fs_t;

const ENTRY_POINTS: [(&str, MountFn, &str); 2] = [
    (
        "fs_ext4_mount_with_fs_core_device",
        fs_ext4_mount_with_fs_core_device,
        "mount via fs_core handle",
    ),
    (
        "fs_ext4_mount_with_fs_core_device_lazy",
        fs_ext4_mount_with_fs_core_device_lazy,
        "mount_lazy via fs_core handle",
    ),
];

#[test]
fn a_null_handle_is_refused_with_einval() {
    for (name, mount, _) in ENTRY_POINTS {
        let fs = unsafe { mount(std::ptr::null_mut()) };
        assert!(fs.is_null(), "{name} mounted a null handle");
        assert_eq!(fs_ext4_last_errno(), EINVAL, "{name}");
        assert_eq!(last_error(), "null fs_core handle", "{name}");
    }
}

#[test]
fn a_formatted_volume_mounts_through_either_entry_point() {
    for (name, mount, _) in ENTRY_POINTS {
        let image = formatted();
        let h = handle(&image);
        let fs = unsafe { mount(h) };
        assert!(!fs.is_null(), "{name}: {}", last_error());
        assert_eq!(fs_ext4_last_errno(), 0, "{name}");
        let mut attr: fs_ext4_attr_t = unsafe { std::mem::zeroed() };
        let rc = unsafe { fs_ext4_stat(fs, c"/".as_ptr(), &mut attr) };
        assert_eq!(rc, 0, "{name}: stat /: {}", last_error());
        assert_eq!(attr.inode, 2, "{name}");
        unsafe {
            fs_ext4_umount(fs);
            fs_core::ffi::fs_core_device_close(h);
        }
    }
}

/// Each entry point reaches its own mount variant: the error a refused
/// mount reports names the variant that refused it.
#[test]
fn each_entry_point_reaches_its_own_mount_variant() {
    for (name, mount, context) in ENTRY_POINTS {
        let image = ImageDev::new("capi-fs-core-zeroed", VOL);
        let h = handle(&image);
        let fs = unsafe { mount(h) };
        assert!(fs.is_null(), "{name} mounted a zeroed device");
        let err = last_error();
        assert!(
            err.starts_with(&format!("{context}: ")),
            "{name} reported {err:?}, not an error from `{context}`"
        );
        unsafe { fs_core::ffi::fs_core_device_close(h) };
    }
}
