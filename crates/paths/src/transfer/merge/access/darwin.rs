use super::DestinationAccess;
use rustix::io::Errno;
use std::ffi::{c_int, c_void};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::AsRawFd as _;
use std::ptr::{self, NonNull};

const FIRST_ENTRY: c_int = 0;
const NEXT_ENTRY: c_int = -1;
const EXTENDED_DENY: c_int = 2;

#[expect(unsafe_code, reason = "Darwin exposes extended ACLs through its C API")]
unsafe extern "C" {
    fn acl_get_fd(fd: c_int) -> *mut c_void;
    fn acl_get_entry(acl: *mut c_void, index: c_int, entry: *mut *mut c_void) -> c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
    fn acl_free(acl: *mut c_void) -> c_int;
}

struct Acl(NonNull<c_void>);

impl Drop for Acl {
    fn drop(&mut self) {
        #[expect(unsafe_code, reason = "Darwin requires acl_free for an owned ACL")]
        // SAFETY: The only constructor takes ownership of the result of acl_get_fd.
        unsafe {
            acl_free(self.0.as_ptr());
        }
    }
}

impl Acl {
    fn denies_only(&mut self) -> io::Result<bool> {
        let mut index = FIRST_ENTRY;
        loop {
            let mut entry = ptr::null_mut();
            #[expect(unsafe_code, reason = "Read the next entry from the open ACL")]
            // SAFETY: The ACL is live. Darwin writes its borrowed entry into this slot.
            if unsafe { acl_get_entry(self.0.as_ptr(), index, &raw mut entry) } != 0 {
                let error = io::Error::last_os_error();
                // Darwin reports EINVAL after the last entry.
                return if index == NEXT_ENTRY
                    && error.raw_os_error() == Some(Errno::INVAL.raw_os_error())
                {
                    Ok(true)
                } else {
                    Err(error)
                };
            }
            let mut tag = 0;
            #[expect(unsafe_code, reason = "Read the access rule on this entry")]
            // SAFETY: The entry belongs to the live ACL and the tag is writable.
            if unsafe { acl_get_tag_type(entry, &raw mut tag) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if tag != EXTENDED_DENY {
                return Ok(false);
            }
            index = NEXT_ENTRY;
        }
    }
}

pub(super) fn check(file: &File, metadata: &Metadata, access: DestinationAccess) -> io::Result<()> {
    #[expect(
        unsafe_code,
        reason = "Read the ACL on the existing destination handle"
    )]
    // SAFETY: The borrowed file keeps the descriptor open for the call.
    let value = unsafe { acl_get_fd(file.as_raw_fd()) };
    let Some(value) = NonNull::new(value) else {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(Errno::NOENT.raw_os_error()) {
            Ok(())
        } else {
            Err(error)
        };
    };
    let mut acl = Acl(value);
    if metadata.is_dir() && access.preserves_directory_modes() && acl.denies_only()? {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Use a copy destination without extended access rules",
    ))
}
