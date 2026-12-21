//! Kade desktop application and client connections.

pub mod connection;
mod running_pair;

use kade_config::theme;

#[cfg(test)]
pub(crate) fn test_pane(number: usize) -> kade_client::PaneId {
    kade_client::PaneIds::new().nth(number - 1).unwrap()
}
