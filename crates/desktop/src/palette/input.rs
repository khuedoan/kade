use super::Desktop;
use super::render::PickerRows;
use crate::components::query_field::{self, FieldOwner, FieldRef};

#[derive(Clone, Copy, Eq, PartialEq)]
enum PickerAction {
    Accept,
    Earlier(usize),
    Later(usize),
}
