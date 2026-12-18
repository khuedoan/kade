//! Read process details from `libproc` and `sysctl`.

use super::{ARGUMENT_LIMIT, PROCESS_LIMIT, Stat, label};
use kade_protocol::tunnel::Listener;
use rustix::process;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::mem::{offset_of, size_of};
use std::num::NonZeroU16;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;
use std::ptr;

// These are absent from the libc crate. See sys/proc_info.h.
const PROC_PIDFDVNODEPATHINFO: i32 = 2;
const PROC_PIDFDSOCKETINFO: i32 = 3;
const FD_SOCKET: u32 = 2;
const SOCKET_TCP: u32 = 2;
const TCP_LISTEN: u32 = 1;
const SOCKET_INFO_SIZE: usize = 792;
const SOCKET_KIND: usize = 256;
const SOCKET_LOCAL_PORT: usize = 268;
const SOCKET_TCP_STATE: usize = 344;
const FILE_INFO_SIZE: usize = 24;

fn number(bytes: &[u8], at: usize) -> u32 {
    let field = bytes[at..at + 4].try_into().expect("four bytes");
    u32::from_ne_bytes(field)
}

fn path(bytes: &[u8]) -> Option<PathBuf> {
    let end = bytes.iter().position(|byte| *byte == 0)?;
    let path = PathBuf::from(OsString::from_vec(bytes[..end].to_vec()));
    path.is_absolute().then_some(path)
}

/// Fill a zeroed record. The kernel must return exactly its size.
fn info(pid: u32, flavor: i32, size: usize) -> Option<Vec<u8>> {
    let mut record = vec![0; size];
    #[expect(unsafe_code, reason = "macOS describes processes through libproc")]
    // SAFETY: The kernel writes at most `size` bytes into a buffer of that length.
    let count = unsafe {
        libc::proc_pidinfo(
            pid.try_into().ok()?,
            flavor,
            0,
            record.as_mut_ptr().cast(),
            size.try_into().ok()?,
        )
    };
    (usize::try_from(count).ok()? == size).then_some(record)
}

fn descriptor(pid: u32, fd: i32, flavor: i32, size: usize) -> Option<Vec<u8>> {
    let mut record = vec![0; size];
    #[expect(unsafe_code, reason = "macOS describes open files through libproc")]
    // SAFETY: The kernel writes at most `size` bytes into a buffer of that length.
    let count = unsafe {
        libc::proc_pidfdinfo(
            pid.try_into().ok()?,
            fd,
            flavor,
            record.as_mut_ptr().cast(),
            size.try_into().ok()?,
        )
    };
    (usize::try_from(count).ok()? == size).then_some(record)
}

pub(crate) fn stat(pid: u32) -> Option<Stat> {
    use libc::proc_bsdinfo as Info;

    let record = info(pid, libc::PROC_PIDTBSDINFO, size_of::<Info>())?;
    let field = |at| number(&record, at);
    if field(offset_of!(Info, pbi_status)) == libc::SZOMB {
        return None;
    }

    let pid = process::Pid::from_raw(pid.try_into().ok()?)?;
    let session = process::getsid(Some(pid)).ok()?;
    let wide = |at: usize| u64::from_ne_bytes(record[at..at + 8].try_into().expect("eight bytes"));
    let terminal = field(offset_of!(Info, e_tdev));

    Some(Stat {
        user: field(offset_of!(Info, pbi_uid)),
        parent: field(offset_of!(Info, pbi_ppid)),
        group: field(offset_of!(Info, pbi_pgid)),
        session: session.as_raw_pid().try_into().ok()?,
        terminal: if terminal == u32::MAX {
            0
        } else {
            terminal.into()
        },
        foreground: Some(field(offset_of!(Info, e_tpgid))).filter(|group| *group != 0),
        start: wide(offset_of!(Info, pbi_start_tvsec)) * 1_000_000
            + wide(offset_of!(Info, pbi_start_tvusec)),
    })
}

/// The kernel returns a count, the executable path, padding, then the arguments.
pub(crate) fn arguments(pid: u32) -> Option<Vec<u8>> {
    let mut request = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid.try_into().ok()?];
    // The environment follows the arguments and can exceed any useful limit.
    let mut bytes = vec![0; 1024 * 1024];
    let mut length = bytes.len();
    #[expect(
        unsafe_code,
        reason = "Only sysctl returns another process's arguments"
    )]
    // SAFETY: The request has three elements. The kernel writes at most `length` bytes.
    let status = unsafe {
        libc::sysctl(
            request.as_mut_ptr(),
            3,
            bytes.as_mut_ptr().cast(),
            &raw mut length,
            ptr::null_mut(),
            0,
        )
    };
    if status != 0 || length < 4 {
        return None;
    }
    bytes.truncate(length);

    let count = usize::try_from(number(&bytes, 0)).ok()?;
    let rest = &bytes[4..];
    let path_end = rest.iter().position(|byte| *byte == 0)?;
    let start = path_end + rest[path_end..].iter().position(|byte| *byte != 0)?;
    let arguments = &rest[start..];
    let end = arguments
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == 0)
        .nth(count.checked_sub(1)?)?
        .0;
    (end < ARGUMENT_LIMIT).then(|| arguments[..=end].to_vec())
}

pub(crate) fn directory(pid: u32) -> Option<PathBuf> {
    use libc::{proc_vnodepathinfo as Info, vnode_info_path as Vnode};

    let record = info(pid, libc::PROC_PIDVNODEPATHINFO, size_of::<Info>())?;
    path(&record[offset_of!(Info, pvi_cdir) + offset_of!(Vnode, vip_path)..])
}

pub(crate) fn executable(pid: u32) -> Option<PathBuf> {
    let mut bytes = vec![0; usize::try_from(libc::PROC_PIDPATHINFO_MAXSIZE).ok()?];
    #[expect(unsafe_code, reason = "macOS returns the executable through libproc")]
    // SAFETY: The kernel writes at most the given number of bytes.
    let count = unsafe {
        libc::proc_pidpath(
            pid.try_into().ok()?,
            bytes.as_mut_ptr().cast(),
            bytes.len().try_into().ok()?,
        )
    };
    bytes.truncate(usize::try_from(count).ok()?);
    bytes.push(0);
    path(&bytes)
}

/// The terminal behind standard output. `None` for a file or a pipe.
pub(crate) fn output(pid: u32) -> Option<PathBuf> {
    use libc::vnode_info_path as Vnode;

    let size = FILE_INFO_SIZE + size_of::<Vnode>();
    let record = descriptor(pid, 1, PROC_PIDFDVNODEPATHINFO, size)?;
    path(&record[FILE_INFO_SIZE + offset_of!(Vnode, vip_path)..]).filter(|path| {
        path.to_str()
            .is_some_and(|path| path.starts_with("/dev/ttys"))
    })
}

fn children(pid: u32) -> Vec<u32> {
    let mut found = [0_i32; PROCESS_LIMIT];
    let Ok(pid) = pid.try_into() else {
        return Vec::new();
    };
    #[expect(unsafe_code, reason = "macOS lists child processes through libproc")]
    // SAFETY: The kernel writes at most the size of the array.
    let count = unsafe {
        libc::proc_listchildpids(
            pid,
            found.as_mut_ptr().cast(),
            size_of_val(&found).try_into().expect("bounded array"),
        )
    };
    let count = usize::try_from(count).unwrap_or_default();
    found
        .into_iter()
        .take(count)
        .filter_map(|pid| u32::try_from(pid).ok().filter(|pid| *pid != 0))
        .collect()
}

fn sockets(pid: u32) -> Vec<i32> {
    use libc::proc_fdinfo as Entry;

    let entry = size_of::<Entry>();
    let mut bytes = vec![0; 4096 * entry];
    let (Ok(process), Ok(size)) = (pid.try_into(), bytes.len().try_into()) else {
        return Vec::new();
    };
    #[expect(unsafe_code, reason = "macOS lists open files through libproc")]
    // SAFETY: The kernel writes at most `size` bytes into the buffer.
    let count = unsafe {
        libc::proc_pidinfo(
            process,
            libc::PROC_PIDLISTFDS,
            0,
            bytes.as_mut_ptr().cast(),
            size,
        )
    };
    bytes.truncate(usize::try_from(count).unwrap_or_default());
    bytes
        .chunks_exact(entry)
        .filter(|record| number(record, offset_of!(Entry, proc_fdtype)) == FD_SOCKET)
        .map(|record| number(record, offset_of!(Entry, proc_fd)).cast_signed())
        .collect()
}

/// TCP ports on which this process or its descendants listen.
pub(crate) fn listeners(root: u32) -> Vec<Listener> {
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    let mut result = BTreeSet::new();

    while let Some(pid) = pending.pop() {
        if seen.len() >= PROCESS_LIMIT || result.len() >= Listener::LIMIT {
            break;
        }
        if !seen.insert(pid) {
            continue;
        }
        pending.extend(children(pid));

        for fd in sockets(pid) {
            let Some(socket) = descriptor(pid, fd, PROC_PIDFDSOCKETINFO, SOCKET_INFO_SIZE) else {
                continue;
            };
            if number(&socket, SOCKET_KIND) != SOCKET_TCP
                || number(&socket, SOCKET_TCP_STATE) != TCP_LISTEN
            {
                continue;
            }

            // The kernel stores the port in network order in the low half of an int.
            let [high, low] = [socket[SOCKET_LOCAL_PORT], socket[SOCKET_LOCAL_PORT + 1]];
            let Some(port) = NonZeroU16::new(u16::from_be_bytes([high, low])) else {
                continue;
            };
            let process = executable(pid)
                .and_then(|path| Some(label(path.file_name()?.to_str()?)))
                .unwrap_or_default();
            result.insert(Listener { port, pid, process });
        }
    }

    result.into_iter().take(Listener::LIMIT).collect()
}
