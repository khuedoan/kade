use super::controls::{self, ROW_BUTTON};
use super::sections::Disclosure;
use crate::hosts::HostViewId;
use gpui::prelude::*;

struct DraggedHost(HostViewId);
