//! Finite workflows. Opening the window and populating tabs are untimed.

mod drag;

use self::drag::Drag;
use super::fixture::{self, Fixture};
use gpui::{App, BenchAppContext, Window};
use kade_client::PaneId;
use kade_desktop::scene::{Builtin, Driver, State};
use kade_protocol::api::window::SplitDirection;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{fmt, thread};

#[derive(Clone, Copy, Debug)]
pub(super) enum Case {
    SplitZoom,
    SidebarFind,
    NarrowFind,
    FloatDock,
    DragDivider,
    Overview16,
}

pub(super) const CASES: [Case; 6] = [
    Case::SplitZoom,
    Case::SidebarFind,
    Case::NarrowFind,
    Case::FloatDock,
    Case::DragDivider,
    Case::Overview16,
];

impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

enum Step {
    Split,
    Zoom,
    Restore,
    Float,
    Dock,
    ToggleSidebar,
    Find,
    Type(&'static str, &'static str),
    Dismiss,
    Overview,
    Previous,
    Select,
    Drag(drag::Step),
}

impl Case {
    const fn steps(self) -> &'static [Step] {
        match self {
            Self::SplitZoom => &[Step::Split, Step::Zoom, Step::Restore],
            Self::SidebarFind => &[
                Step::ToggleSidebar,
                Step::Find,
                Step::Type("t", "t"),
                Step::Type("a", "ta"),
                Step::Type("s", "tas"),
                Step::Type("k", "task"),
                Step::Dismiss,
                Step::ToggleSidebar,
            ],
            Self::NarrowFind => &[
                Step::Find,
                Step::Type("t", "t"),
                Step::Type("a", "ta"),
                Step::Type("backspace", "t"),
                Step::Dismiss,
            ],
            Self::FloatDock => &[Step::Float, Step::Dock],
            Self::Overview16 => &[Step::Overview, Step::Previous, Step::Select],
            Self::DragDivider => &[
                Step::Drag(drag::Step::Hover),
                Step::Drag(drag::Step::Grab),
                Step::Drag(drag::Step::Move(64)),
                Step::Drag(drag::Step::Move(128)),
                Step::Drag(drag::Step::Move(80)),
                Step::Drag(drag::Step::Release),
            ],
        }
    }
}

struct Run<'bench, 'measurement> {
    fixture: Fixture<'bench, 'measurement>,
    case: Case,
    start: State,
    drag: Option<Drag>,
    turns: usize,
    done: Arc<AtomicBool>,
}

fn add_pane(driver: &Driver, window: &Window, cx: &mut App) -> PaneId {
    let id = driver
        .state(window, cx)
        .focus
        .expect("new focused terminal");
    fixture::populate(driver, id, 64, cx);
    id
}

impl<'bench, 'measurement> Run<'bench, 'measurement> {
    fn prepare(case: Case, cx: &mut BenchAppContext<'bench, 'measurement>) -> Self {
        let fixture = Fixture::open(cx);
        match case {
            Case::NarrowFind => {
                for _ in 1..4 {
                    fixture.inspect(|driver, window, cx| {
                        driver.command(Builtin::Split(SplitDirection::Right), window, cx);
                        add_pane(driver, window, cx);
                    });
                    cx.run_until_idle();
                }
                fixture.inspect(|driver, window, cx| {
                    driver.command(Builtin::BalanceSplits, window, cx);
                });
                let view = fixture.state();
                assert_eq!(view.panes.len(), 4, "missing narrow pane");
                assert!(
                    view.panes.iter().all(|pane| pane.tile.width() < 330),
                    "expected narrow titles"
                );
            }
            Case::DragDivider | Case::FloatDock => fixture.inspect(|driver, window, cx| {
                driver.command(Builtin::Split(SplitDirection::Right), window, cx);
                add_pane(driver, window, cx);
            }),
            Case::Overview16 => fixture.populate_overview(fixture::History::Logs),
            Case::SplitZoom | Case::SidebarFind => {}
        }
        cx.run_until_idle();

        let start = fixture.state();
        let drag = matches!(case, Case::DragDivider).then(|| Drag::new(&start));
        Self {
            fixture,
            case,
            start,
            drag,
            turns: 0,
            done: Arc::default(),
        }
    }

    fn advance(&mut self, turn: u64, window: &mut Window, cx: &mut App) {
        assert_eq!(usize::try_from(turn), Ok(self.turns), "missing input turn");
        let driver = &self.fixture.driver;
        let steps = self.case.steps();
        let step = &steps[self.turns];

        match step {
            Step::Split => {
                fixture::press("alt-enter", window, cx);
                let second = add_pane(driver, window, cx);
                assert_ne!(second, self.fixture.first, "split must focus a new pane");
                let view = driver.state(window, cx);
                let [left, right] = &view.panes[..] else {
                    panic!("expected a split")
                };
                assert_eq!(left.tile.right, right.tile.left, "expected a wide split");
            }
            Step::Zoom | Step::Restore => {
                fixture::press("alt-f", window, cx);
                let view = driver.state(window, cx);
                assert_eq!(
                    view.zoomed,
                    matches!(step, Step::Zoom),
                    "zoom state did not change"
                );
                assert_eq!(
                    view.panes.len(),
                    if view.zoomed { 1 } else { 2 },
                    "unexpected zoom layout"
                );
            }
            Step::Float | Step::Dock => {
                driver.command(Builtin::FloatOrDockPane, window, cx);
                let view = driver.state(window, cx);
                let active = view
                    .panes
                    .iter()
                    .find(|pane| Some(pane.id) == self.start.focus)
                    .expect("original focused pane remains visible");
                assert_eq!(
                    active.floating,
                    matches!(step, Step::Float),
                    "floating state"
                );
                assert_eq!(view.focus, self.start.focus, "floating changed focus");
            }
            Step::ToggleSidebar => {
                let before = driver.state(window, cx).sidebar_width;
                fixture::press("alt-s", window, cx);
                assert_ne!(
                    before,
                    driver.state(window, cx).sidebar_width,
                    "sidebar ignored"
                );
            }
            Step::Find => {
                fixture::press("ctrl-shift-f", window, cx);
                assert_eq!(
                    driver.state(window, cx).find.as_deref(),
                    Some(""),
                    "Find did not open"
                );
            }
            Step::Type(key, query) => {
                fixture::press(key, window, cx);
                assert_eq!(
                    driver.state(window, cx).find.as_deref(),
                    Some(*query),
                    "Find input lost or reordered"
                );
            }
            Step::Dismiss => {
                fixture::press("escape", window, cx);
                assert_eq!(driver.state(window, cx).find, None, "Find did not close");
            }
            Step::Overview => {
                fixture::press("alt-g", window, cx);
                assert!(driver.state(window, cx).overview, "overview did not open");
            }
            Step::Previous => fixture::press("left", window, cx),
            Step::Select => fixture::press("enter", window, cx),
            Step::Drag(input) => self
                .drag
                .as_mut()
                .expect("divider setup")
                .send(*input, driver, window, cx),
        }

        self.turns += 1;
        if self.turns == steps.len() {
            self.done.store(true, Ordering::Release);
        }
    }
}

impl Drop for Run<'_, '_> {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }

        assert_eq!(self.turns, self.case.steps().len(), "incomplete session");
        let end = self.fixture.state();
        assert_eq!(end.tabs, self.start.tabs, "workflow changed tab count");
        assert_eq!(
            end.sidebar_width, self.start.sidebar_width,
            "sidebar width changed"
        );
        assert!(
            !end.overview && !end.zoomed && end.find.is_none(),
            "unfinished action"
        );
        for pane in &end.panes {
            assert!(pane.live && pane.terminal.is_some(), "missing terminal");
            assert_eq!(pane.frame_grid, Some(pane.grid), "stale final grid");
        }

        match self.case {
            Case::SplitZoom | Case::DragDivider | Case::FloatDock => assert_eq!(
                end.panes.len(),
                2,
                "expected both terminals after the session"
            ),
            Case::Overview16 => {
                assert_eq!(end.index + 1, self.start.index, "wrong overview selection");
                assert_ne!(end.tab, self.start.tab, "overview kept the previous tab");
            }
            Case::SidebarFind | Case::NarrowFind => {
                assert_eq!(end.focus, self.start.focus, "Find changed the focused pane");
            }
        }
    }
}

pub(super) fn measure(case: Case, cx: &mut BenchAppContext) {
    cx.bench_renderer_session(
        Duration::from_secs(2),
        |cx| {
            let run = Run::prepare(case, cx);
            let window = run.fixture.window.into();
            let done = Arc::clone(&run.done);
            (run, window, done)
        },
        Run::advance,
    );
}
