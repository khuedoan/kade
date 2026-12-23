//! Desktop update sources, installation, and channel preferences.

mod installation;
mod preferences;
mod source;
mod view;

use kade_release::Channel;

pub(crate) use self::installation::relaunch;
pub(crate) use self::view::{NOTIFICATION_TAG, install, show};
