use super::WorkspaceView;
use super::grid::{Grid, PaneClock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Wait,
    Resume,
    Interrupt,
}
