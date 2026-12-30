use std::{ffi::CString, os::unix::ffi::OsStrExt, path::Path};

pub(crate) fn available_bytes(path: &Path) -> Option<i64> {
    let name = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is NUL-terminated, and statvfs fills stats on success.
    let stats = unsafe {
        if libc::statvfs(name.as_ptr(), stats.as_mut_ptr()) != 0 {
            return None;
        }
        stats.assume_init()
    };
    Some((stats.f_frsize as i64).saturating_mul(stats.f_bavail as i64))
}
