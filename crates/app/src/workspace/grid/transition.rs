use crate::blocks::terminal::Emulator;
use crate::components::navigation::PaneBounds;
use crate::layout::{Layer, Layout, Tile};
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use crate::workspace::grid::Grid;
use gpui::Window;
use kade_client::PaneId;
use std::time::{Duration, Instant};

pub(crate) struct LayoutFrame {
    original: Vec<Tile>,
    target: Vec<Tile>,
    reversed: bool,
    pub(super) deadline: Instant,
}

fn tiles(layers: &[Layer]) -> impl Iterator<Item = &Tile> {
    layers.iter().flat_map(|layer| &layer.tiles)
}

pub(super) fn settled_layers(layout: &Layout, workspace: PaneBounds) -> Vec<Layer> {
    if layout.single_pane(workspace.width()) {
        layout
            .focused()
            .map(|id| Layer::single(id, workspace))
            .into_iter()
            .collect()
    } else {
        layout.layers(workspace, None, None)
    }
}

impl LayoutFrame {
    fn start(layout: &Layout, workspace: PaneBounds, now: Instant) -> Self {
        Self {
            original: tiles(&settled_layers(layout, workspace)).copied().collect(),
            target: Vec::new(),
            reversed: false,
            deadline: now + Duration::from_millis(20),
        }
    }

    fn retarget(&mut self, layers: &[Layer]) {
        self.reversed = !self.target.is_empty() && tiles(layers).eq(&self.original);

        self.target.clear();
        self.target.extend(tiles(layers).copied());
    }

    fn waiting(
        &self,
        layers: &[Layer],
        now: Instant,
        mut pending: impl FnMut(PaneId) -> bool,
    ) -> bool {
        now < self.deadline
            && tiles(layers).eq(&self.target)
            && (self.reversed || self.target.iter().any(|tile| pending(tile.id)))
    }
}

impl Desktop {
    pub(crate) fn rearrange_panes(&mut self, w: &Window, edit: impl FnOnce(&mut Self)) {
        let (width, height) = self.grid.pane_viewport.size;
        if self.input.drag.pane.is_some()
            || !self.sidebar.can_dock_sidebar(Self::window_width(w))
            || width <= 0
            || height <= 0
        {
            self.cancel_pane_drag();
            edit(self);
            return;
        }

        let workspace = PaneBounds::new(width, height);
        let mut frame = self.grid.layout_frame.take().unwrap_or_else(|| {
            LayoutFrame::start(
                self.workspace.layout(),
                workspace,
                self.grid.pane_clock.now(),
            )
        });
        edit(self);
        let layers = settled_layers(self.workspace.layout(), workspace);
        self.fit_layers(workspace, &layers);
        for tile in &frame.original {
            if let Some(pane) = self.workspace.blocks.terminals.get(&tile.id) {
                pane.terminal_bounds.set(None);
            }
        }
        frame.retarget(&layers);
        self.grid.layout_frame = Some(frame);
    }
}

impl Grid {
    pub(super) fn update_resize_hold(&mut self, workspace: &mut WorkspaceView, layers: &[Layer]) {
        let Some(pending) = &self.layout_frame else {
            return;
        };

        if !pending.waiting(layers, self.pane_clock.now(), |id| {
            workspace
                .blocks
                .terminals
                .get_mut(&id)
                .and_then(|pane| pane.screen_mut())
                .is_some_and(Emulator::waiting_for_resize)
        }) {
            self.layout_frame = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "visual-tests")]
    #[gpui::test(iterations = 16)]
    fn a_reply_before_at_or_after_the_layout_deadline(cx: &gpui::TestAppContext) {
        use crate::workspace::grid::PaneClock;

        let clock = cx.update(PaneClock::new);
        let executor = cx.executor();
        let workspace = PaneBounds::new(1120, 720);

        for reply in [19, 20, 21] {
            let mut pane_ids = kade_client::PaneIds::new();
            let mut layout = Layout::new();
            layout.add(&mut pane_ids);
            let editor = layout.add(&mut pane_ids);
            let start = clock.now();
            let mut frame = LayoutFrame::start(&layout, workspace, start);

            layout.toggle_zoom();
            let zoom = settled_layers(&layout, workspace);
            frame.retarget(&zoom);

            for elapsed in 0..=22 {
                let now = clock.now();
                assert_eq!(now - start, Duration::from_millis(elapsed));
                let waiting = frame.waiting(&zoom, now, |id| id == editor && elapsed < reply);
                assert_eq!(waiting, elapsed < reply.min(20));

                executor.advance_clock(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn an_empty_zoomed_tab_has_no_terminal_to_resize() {
        let mut layout = Layout::new();
        layout.toggle_zoom();
        assert!(settled_layers(&layout, PaneBounds::new(1120, 720)).is_empty());
    }

    #[test]
    fn zoom_waits_only_for_the_visible_editor_and_expires_on_a_layout_change() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        let hidden = layout.add(&mut pane_ids);
        let editor = layout.add(&mut pane_ids);
        let workspace = PaneBounds::new(1120, 720);
        let now = Instant::now();
        let mut frame = LayoutFrame::start(&layout, workspace, now);

        layout.toggle_zoom();
        let zoom = settled_layers(&layout, workspace);
        frame.retarget(&zoom);

        assert_eq!(frame.target.len(), 1);
        assert_eq!(frame.target[0].bounds(), workspace);
        assert!(!frame.waiting(&zoom, now, |id| id == hidden));
        assert!(frame.waiting(&zoom, now, |id| id == editor));
        assert!(!frame.waiting(&zoom, frame.deadline, |_| true));

        let resized = settled_layers(&layout, PaneBounds::new(1060, 720));
        assert!(!frame.waiting(&resized, now, |_| true));

        layout.toggle_zoom();
        let original = settled_layers(&layout, workspace);
        assert!(tiles(&original).eq(&frame.original));
        assert_eq!(frame.original.len(), 2);
        assert!(!frame.waiting(&original, now, |_| true));
    }

    #[test]
    fn lean_layout_frames() {
        let start = Instant::now();
        let at = |micros| start + Duration::from_micros(micros);
        let workspace = PaneBounds::new(1120, 720);
        let resized = PaneBounds::new(1060, 720);

        for line in include_str!("../../../tests/fixtures/redraw.tsv").lines() {
            let [
                edits,
                now,
                request,
                wake,
                idle,
                background,
                foreground,
                changed,
            ]: [u64; 8] = line
                .split('\t')
                .map(|n| n.parse().unwrap())
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();

            let mut pane_ids = kade_client::PaneIds::new();
            let mut layout = Layout::new();
            let hidden = layout.add(&mut pane_ids);
            let editor = layout.add(&mut pane_ids);
            let mut frame = LayoutFrame::start(&layout, workspace, start);

            for _ in 0..edits {
                layout.toggle_zoom();
                frame.retarget(&settled_layers(&layout, workspace));
            }

            let layers = settled_layers(&layout, workspace);
            for (pending, expected) in [
                (None, idle),
                (Some(hidden), background),
                (Some(editor), foreground),
            ] {
                let waiting = frame.waiting(&layers, at(now), |id| Some(id) == pending);
                assert_eq!(u64::from(waiting), expected, "{line}, pending {pending:?}");
            }

            let moved = settled_layers(&layout, resized);
            assert_eq!(
                u64::from(frame.waiting(&moved, at(now), |_| true)),
                changed,
                "{line}"
            );

            assert_eq!(
                super::super::clock::timer_deadline(at(now), at(request), Some(frame.deadline)),
                at(wake),
                "{line}"
            );
        }
    }

    #[test]
    fn floating_an_editor_waits_for_the_resized_background_too() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        let background = layout.add(&mut pane_ids);
        let editor = layout.add(&mut pane_ids);
        let workspace = PaneBounds::new(1120, 720);
        let now = Instant::now();
        let mut frame = LayoutFrame::start(&layout, workspace, now);

        layout.toggle_floating(1120, 720);
        let layers = settled_layers(&layout, workspace);
        frame.retarget(&layers);

        assert_eq!(frame.target[0].bounds(), workspace);
        assert!(layers[1].floating.is_some());
        assert!(frame.waiting(&layers, now, |id| id == background));
        assert!(frame.waiting(&layers, now, |id| id == editor));
        assert!(!frame.waiting(&layers, now, |_| false));
    }
}
