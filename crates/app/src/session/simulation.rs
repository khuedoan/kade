//! Drive the production input queue with an in-memory terminal.
use super::scene_process;
use kade_client::PaneId;
use kade_client::terminal::viewer::{Driver, InputSender, ViewerPlan};
#[cfg(all(test, feature = "visual-tests", debug_assertions))]
use kade_protocol::ProcessRef;
use kade_protocol::terminal::{GridSize, Input};

pub(crate) struct SceneViewer {
    driver: Driver,
    launch: ViewerPlan,
}

impl SceneViewer {
    pub(crate) fn new(id: PaneId, name: &str, launch: ViewerPlan) -> (InputSender, Self) {
        let (input, driver) = launch.simulate(id, scene_process(name));
        (input, Self { driver, launch })
    }

    pub(crate) fn take_launch_size(&self) -> Option<GridSize> {
        let ViewerPlan::Managed(pending) = &self.launch else {
            return None;
        };

        pending.take_grid()
    }

    #[cfg(all(test, feature = "visual-tests", debug_assertions))]
    pub(crate) const fn watched_process(&self) -> Option<ProcessRef> {
        self.launch.process()
    }

    pub(crate) fn drain(&self) -> Vec<Input> {
        self.driver.drain()
    }
}
