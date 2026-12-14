use rustix::fs::{self, AtFlags, FileType};
use rustix::io::Errno;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd as _, AsRawFd as _, BorrowedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::FileExt as _;
use std::path::Path;

const APPLE_DOUBLE_V2: [u8; 8] = [0, 5, 0x16, 7, 0, 2, 0, 0];

const ATTRIBUTES: libc::attrlist = libc::attrlist {
    bitmapcount: libc::ATTR_BIT_MAP_COUNT,
    reserved: 0,
    commonattr: 0,
    volattr: 0,
    dirattr: 0,
    fileattr: 0,
    forkattr: 0,
};

pub(super) struct Names<'a> {
    directory: BorrowedFd<'a>,
    companions: OnceCell<bool>,
}

impl<'a> Names<'a> {
    pub(super) const fn new(directory: BorrowedFd<'a>) -> Self {
        Self {
            directory,
            companions: OnceCell::new(),
        }
    }

    fn uses_companions(&self) -> bool {
        *self
            .companions
            .get_or_init(|| uses_companions(self.directory))
    }

    pub(super) fn member<'b>(&self, name: &'b CStr) -> Option<Cow<'b, CStr>> {
        let name = self.stored(name);
        if let Some(sibling) = name.to_bytes().strip_prefix(b"._")
            && !matches!(sibling, b"" | b"." | b"..")
            && self.uses_companions()
            && is_companion(
                self.directory,
                OsStr::from_bytes(name.to_bytes()),
                OsStr::from_bytes(sibling),
            )
        {
            return None;
        }
        Some(name)
    }

    pub(super) fn stored<'b>(&self, listed: &'b CStr) -> Cow<'b, CStr> {
        // Darwin can list a decomposed name that openat accepts but unlinkat and renameat reject.
        if !listed.to_bytes().is_ascii()
            && self.uses_companions()
            && let Some(name) = stored_name(self.directory, listed)
        {
            return Cow::Owned(name);
        }
        Cow::Borrowed(listed)
    }
}

// macOS can replace an independent ._name even when the caller creates name with O_EXCL.
pub(super) fn check_companion(directory: &File, name: &OsStr) -> io::Result<()> {
    let directory = directory.as_fd();
    if !uses_companions(directory) {
        return Ok(());
    }
    let mut companion = OsString::from("._");
    companion.push(name);
    match fs::statat(directory, &companion, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT | Errno::NAMETOOLONG) => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) if is_companion(directory, &companion, name) => Ok(()),
        Ok(_) => Err(Errno::EXIST.into()),
    }
}

fn is_companion(directory: BorrowedFd<'_>, name: &OsStr, sibling: &OsStr) -> bool {
    let flags = AtFlags::SYMLINK_NOFOLLOW;
    if fs::statat(directory, sibling, flags).is_err() {
        return false;
    }
    let Ok(stat) = fs::statat(directory, name, flags) else {
        return false;
    };
    let kind = FileType::from_raw_mode(stat.st_mode);
    if kind != FileType::RegularFile {
        return false;
    }
    let Ok(file) = super::open_ordinary(directory, Path::new(name), kind) else {
        return false;
    };
    let mut header = [0; 26];
    if file.read_exact_at(&mut header, 0).is_err() || !header.starts_with(&APPLE_DOUBLE_V2) {
        return false;
    }
    let entries = u16::from_be_bytes([header[24], header[25]]);
    entries > 0 && stat.st_size >= 26 + i64::from(entries) * 12
}

fn uses_companions(directory: BorrowedFd<'_>) -> bool {
    #[repr(C)]
    struct Volume {
        length: u32,
        caps: libc::vol_capabilities_attr_t,
    }
    let mut request = libc::attrlist {
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_CAPABILITIES,
        ..ATTRIBUTES
    };
    let mut volume = Volume {
        length: 0,
        caps: libc::vol_capabilities_attr_t {
            capabilities: [0; 4],
            valid: [0; 4],
        },
    };
    #[expect(
        unsafe_code,
        reason = "Darwin exposes volume capabilities through fgetattrlist"
    )]
    // SAFETY: The directory stays open. The C buffer holds the length and the one requested attribute.
    let result = unsafe {
        libc::fgetattrlist(
            directory.as_raw_fd(),
            (&raw mut request).cast(),
            (&raw mut volume).cast(),
            size_of::<Volume>(),
            0,
        )
    };
    let interfaces = libc::VOL_CAPABILITIES_INTERFACES;
    let native = libc::VOL_CAP_INT_EXTENDED_ATTR;
    result == 0
        && volume.length as usize == size_of::<Volume>()
        && volume.caps.valid[interfaces] & native != 0
        && volume.caps.capabilities[interfaces] & native == 0
}

fn stored_name(directory: BorrowedFd<'_>, listed: &CStr) -> Option<CString> {
    #[repr(C)]
    struct Name {
        length: u32,
        reference: libc::attrreference_t,
        bytes: [u8; libc::PATH_MAX as usize],
    }
    let mut request = libc::attrlist {
        commonattr: libc::ATTR_CMN_NAME,
        ..ATTRIBUTES
    };
    let mut reply = Name {
        length: 0,
        reference: libc::attrreference_t {
            attr_dataoffset: 0,
            attr_length: 0,
        },
        bytes: [0; libc::PATH_MAX as usize],
    };
    #[expect(
        unsafe_code,
        reason = "Darwin exposes the stored name through getattrlistat"
    )]
    // SAFETY: The descriptor and C string stay live. The C buffer has room for the reference and its bytes.
    let result = unsafe {
        libc::getattrlistat(
            directory.as_raw_fd(),
            listed.as_ptr(),
            (&raw mut request).cast(),
            (&raw mut reply).cast(),
            size_of::<Name>(),
            libc::FSOPT_NOFOLLOW.into(),
        )
    };
    let size = reply.reference.attr_length as usize;
    if result != 0
        || usize::try_from(reply.reference.attr_dataoffset).ok()?
            != size_of::<libc::attrreference_t>()
        || (reply.length as usize) < std::mem::offset_of!(Name, bytes) + size
    {
        return None;
    }
    let name = CStr::from_bytes_with_nul(reply.bytes.get(..size)?).ok()?;
    let bytes = name.to_bytes();
    (!matches!(bytes, b"" | b"." | b"..") && !bytes.contains(&b'/')).then(|| name.to_owned())
}
