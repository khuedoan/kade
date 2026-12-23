use super::DraggedSelection;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Left,
    Right,
    Close,
    Session,
    Mute,
    Read,
    Unread,
}
