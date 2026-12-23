use super::{Command, Desktop, Page, Palette, buttons};
use crate::components::chrome::Pressable as _;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, Div, RenderImage, Role, Transformation, Window, div, img,
    percentage, px, rgb,
};

struct ConnectionNotice(String, Ui);
