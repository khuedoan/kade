use linux_raw_sys::general::{
    CIFS_SUPER_MAGIC, EXFAT_SUPER_MAGIC, MSDOS_SUPER_MAGIC, SMB2_SUPER_MAGIC,
};
use rustix::fs::{self, Mode};
use rustix::process::geteuid;
use std::fs::File;
use std::io;

pub(super) fn allows_fixed_mode(
    parent: &File,
    entry: &File,
    opened: &fs::Stat,
) -> io::Result<bool> {
    let kind = fs::fstatfs(entry)?.f_type;
    if !matches!(
        u32::try_from(kind),
        Ok(MSDOS_SUPER_MAGIC | EXFAT_SUPER_MAGIC | CIFS_SUPER_MAGIC | SMB2_SUPER_MAGIC)
    ) {
        return Ok(false);
    }
    let root = fs::fstat(parent)?;
    let additional = Mode::from_raw_mode(opened.st_mode & !root.st_mode);
    Ok(root.st_uid == geteuid().as_raw()
        && root.st_dev == opened.st_dev
        && root.st_gid == opened.st_gid
        && root.st_mode & 0o022 == 0
        && !additional.intersects(Mode::RWXG | Mode::RWXO))
}
