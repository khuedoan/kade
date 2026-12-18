//! Read process details from `/proc`.

use super::{ARGUMENT_LIMIT, PROCESS_LIMIT, Stat, label};
use kade_protocol::tunnel::Listener;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::BufReader;
use std::num::NonZeroU16;
use std::path::PathBuf;

pub(crate) fn stat(pid: u32) -> Option<Stat> {
    use std::os::unix::fs::MetadataExt as _;

    let path = PathBuf::from(format!("/proc/{pid}"));
    let user = path.metadata().ok()?.uid();
    let stat = fs::read_to_string(path.join("stat")).ok()?;

    // comm can itself contain a closing parenthesis or a space.
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
    if fields.next()? == "Z" {
        return None;
    }

    Some(Stat {
        user,
        parent: fields.next()?.parse().ok()?,
        group: fields.next()?.parse().ok()?,
        session: fields.next()?.parse().ok()?,
        terminal: fields.next()?.parse().ok()?,
        foreground: fields.next()?.parse().ok(),
        start: fields.nth(13)?.parse().ok()?,
    })
}

pub(crate) fn arguments(pid: u32) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let file = File::open(format!("/proc/{pid}/cmdline")).ok()?;
    let mut bytes = Vec::new();
    file.take(ARGUMENT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= ARGUMENT_LIMIT).then_some(bytes)
}

pub(crate) fn directory(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

pub(crate) fn executable(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// The terminal behind standard output. `None` for a file or a pipe.
pub(crate) fn output(pid: u32) -> Option<PathBuf> {
    let path = fs::read_link(format!("/proc/{pid}/fd/1")).ok()?;
    path.strip_prefix("/dev/pts")
        .ok()?
        .to_str()?
        .parse::<u32>()
        .ok()?;
    Some(path)
}

fn sockets(root: u32) -> BTreeMap<u64, u32> {
    let mut owners = BTreeMap::new();
    let mut pending = vec![root];
    let mut seen = BTreeSet::new();
    let mut budget = 4096;
    let mut tasks_left = 1024;

    while let Some(pid) = pending.pop() {
        if seen.len() >= PROCESS_LIMIT || budget == 0 {
            break;
        }
        if !seen.insert(pid) {
            continue;
        }

        let base = format!("/proc/{pid}");

        // Linux records a child under the thread that started it.
        if let Ok(tasks) = fs::read_dir(format!("{base}/task")) {
            for task in tasks.take(tasks_left).flatten() {
                tasks_left -= 1;
                if let Ok(children) = fs::read_to_string(task.path().join("children")) {
                    pending.extend(
                        children
                            .split_whitespace()
                            .take(PROCESS_LIMIT.saturating_sub(seen.len() + pending.len()))
                            .filter_map(|s| s.parse::<u32>().ok()),
                    );
                }

                if pending.len() + seen.len() >= PROCESS_LIMIT {
                    break;
                }
            }
        }

        let Ok(files) = fs::read_dir(format!("{base}/fd")) else {
            continue;
        };

        for file in files.take(budget) {
            budget -= 1;
            let Some(target) = file.ok().and_then(|item| fs::read_link(item.path()).ok()) else {
                continue;
            };

            if let Some(inode) = target
                .to_str()
                .and_then(|s| s.strip_prefix("socket:["))
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<u64>().ok())
            {
                owners.entry(inode).or_insert(pid);
            }
        }
    }

    owners
}

/// TCP ports on which this process or its descendants listen.
pub(crate) fn listeners(root: u32) -> Vec<Listener> {
    use std::io::BufRead as _;

    let mut owners = sockets(root);
    let mut result = BTreeSet::new();

    for family in ["tcp", "tcp6"] {
        if owners.is_empty() {
            break;
        }

        let Ok(table) = File::open(format!("/proc/{root}/net/{family}")) else {
            continue;
        };

        for row in BufReader::new(table)
            .lines()
            .skip(1)
            .take(16384)
            .map_while(Result::ok)
        {
            let mut fields = row.split_whitespace();
            let local = fields.nth(1);
            if fields.nth(1) != Some("0A") {
                continue;
            }

            let Some(pid) = fields
                .nth(5)
                .and_then(|s| s.parse::<u64>().ok())
                .and_then(|i| owners.remove(&i))
            else {
                continue;
            };

            let Some(port) = local
                .and_then(|s| s.split_once(':'))
                .and_then(|(_, s)| u16::from_str_radix(s, 16).ok())
                .and_then(NonZeroU16::new)
            else {
                continue;
            };

            let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            let process = label(&name);
            result.insert(Listener { port, pid, process });

            if owners.is_empty() || result.len() == Listener::LIMIT {
                break;
            }
        }

        if result.len() == Listener::LIMIT {
            break;
        }
    }

    result.into_iter().collect()
}
