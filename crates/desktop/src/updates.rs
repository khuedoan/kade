//! Desktop update sources, installation, and channel preferences.

mod installation;
mod preferences;
mod source;

use kade_release::Channel;

pub(crate) use self::installation::relaunch;
