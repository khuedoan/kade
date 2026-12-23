//! Parse the command line and start the native application.

use crate::{hosts, notifications, settings, updates};

use crate::connection::Host;
use anyhow::{Context as _, Result, bail};
use kade_client::connection::{Access, ClientPool, Destination};

const USAGE: &str = "kade-desktop [--local | --host-dir DIRECTORY | --iroh HOST_KEY | --iroh-stdin]...

kade-desktop config check|show [FILE]

With no arguments Kade restores the last open windows and machines. Repeat --iroh to open multiple hosts in one window. Add --local to include this computer. --host-dir connects to a local workspace socket.

To pair a device, run kade peer serve --pair-qr on the host. Read the invitation from standard input with --iroh-stdin. Use --iroh with a host public key after pairing.";

enum Source {
    Other(Host),
    Remote(Destination),
}
