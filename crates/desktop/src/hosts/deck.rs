use super::{Host, HostDeck, HostView, Hosts, Machines};
use crate::hosts::HostViewId;
use gpui::{AppContext as _, Context, Entity, Window};

#[derive(Clone, Copy)]
pub(crate) enum RemoteView {
    Open(HostViewId),
    Denied(HostViewId),
}
