mod clock;
mod content;
mod decoration;
mod drop;
mod file;
mod find;
mod header;
mod scrollbar;
mod title;
mod transition;

pub(crate) use self::clock::PaneClock;
pub(crate) use self::scrollbar::{ScrollBar, ScrollDrag};
pub(crate) use self::transition::LayoutFrame;
use super::drag::PaneDrag;
use crate::blocks::{Block, terminal};
use crate::components::chrome;
use crate::components::chrome::metrics::{BUTTON, WINDOW_CONTROLS_HEIGHT};
use crate::components::navigation::{PaneBounds, with_workspace_gutters};
use crate::layout::{self, Layer, Layout, Tile};
use crate::settings::Settings;
use crate::sidebar::Sidebar;
use crate::window::input::InputState;
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{App, Div, Edges, Window, div, px, rgb};
use kade_client::PaneId;
use kade_config::SidebarPosition;
use kade_protocol::api::window::SplitAxis;
use kade_protocol::terminal::{Geometry, GridSize};
use kade_terminal::ViewportCursor;
use std::time::Duration;

/// Where the visible panes were last drawn.
pub(crate) struct Grid {
    pub(crate) pane_viewport: PaneViewport,
    pub(super) layout_frame: Option<LayoutFrame>,
    pub(crate) pane_clock: PaneClock,
}

impl Grid {
    /// Draw a preview again when its animation or the pane layout needs it.
    pub(crate) fn schedule_preview(&mut self, frame: &Frame, cx: &Context<Desktop>) {
        self.pane_clock
            .preview(frame, self.layout_frame.as_ref(), cx);
    }

    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            pane_viewport: PaneViewport::default(),
            layout_frame: None,
            pane_clock: PaneClock::new(cx),
        }
    }

    fn control_overlap(&self, workspace: PaneBounds, rect: PaneBounds) -> (f32, f32) {
        let (left, right) = self.pane_viewport.controls;
        (
            left - layout::logical_pixels(rect.left),
            right - layout::logical_pixels(workspace.right - rect.right),
        )
    }
}

const CURSOR_BLINK_MS: u64 = 500;

#[derive(Default)]
pub(crate) struct CursorBlink {
    start: Option<(ViewportCursor, u64)>,
}

impl CursorBlink {
    pub(crate) const fn is_running(&self) -> bool {
        self.start.is_some()
    }

    pub(crate) const fn reset(&mut self) {
        self.start = None;
    }

    fn phase(&mut self, cursor: ViewportCursor, now: u64) -> (bool, u64) {
        let start = self.start.get_or_insert((cursor, now));
        if start.0 != cursor {
            *start = (cursor, now);
        }

        let elapsed = now - start.1;
        let next = now.saturating_add(CURSOR_BLINK_MS - elapsed % CURSOR_BLINK_MS);
        ((elapsed / CURSOR_BLINK_MS).is_multiple_of(2), next)
    }
}

pub(crate) struct Frame {
    now_ms: u64,
    next_ms: Option<u64>,
    animating: bool,
    window_active: bool,
}

impl Frame {
    const fn new(now_ms: u64, window_active: bool) -> Self {
        Self {
            now_ms,
            next_ms: None,
            animating: false,
            window_active,
        }
    }

    fn millis(duration: Duration) -> u64 {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
    }

    fn cursor_visible(&mut self, blink: &mut CursorBlink, cursor: Option<ViewportCursor>) -> bool {
        if self.window_active
            && let Some(cursor) = cursor.filter(|c| c.visible && c.blinking)
        {
            let (visible, deadline) = blink.phase(cursor, self.now_ms);
            self.wake_at(deadline);
            visible
        } else {
            blink.reset();
            true
        }
    }

    pub(crate) const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub(crate) fn wake_at(&mut self, deadline: u64) {
        self.next_ms = Some(self.next_ms.map_or(deadline, |next| next.min(deadline)));
    }

    fn wake_after(&mut self, delay: Option<Duration>) {
        if let Some(delay) = delay {
            self.wake_at(self.now_ms.saturating_add(Self::millis(delay)));
        }
    }

    pub(crate) fn terminal(
        &mut self,
        terminal: &mut terminal::Emulator,
    ) -> anyhow::Result<terminal::Frame> {
        if let Ok(Some(deadline)) = terminal.tick_kitty_animations(self.now_ms) {
            self.wake_at(deadline);
        }

        let screen = terminal.frame();
        self.wake_after(terminal.render_delay());
        screen
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Plain,
    Outline,
    Card,
    Floating,
}

impl Surface {
    const fn border(self) -> f32 {
        if matches!(self, Self::Plain) {
            0.
        } else {
            chrome::metrics::BORDER
        }
    }

    fn title_height(self, top: i32) -> f32 {
        let mut height = chrome::PANE_HEADER_HEIGHT;
        if top == 0 && matches!(self, Self::Plain | Self::Outline) {
            height += chrome::metrics::HEADER_CENTER - self.border() - height / 2.;
        }
        height
    }

    fn best_fit_axis(
        self,
        layout: &Layout,
        workspace: PaneBounds,
        sidebar: Option<SidebarPosition>,
    ) -> SplitAxis {
        let Some(tile) = layout
            .display_tiles(workspace.width(), workspace.height())
            .into_iter()
            .find(|tile| Some(tile.id) == layout.focused())
        else {
            return layout.next_split_axis();
        };

        let rect = self.rect(tile.bounds(), workspace, sidebar);
        if rect.width() >= rect.height() {
            SplitAxis::Horizontal
        } else {
            SplitAxis::Vertical
        }
    }

    fn rect(
        self,
        tile: PaneBounds,
        workspace: PaneBounds,
        sidebar: Option<SidebarPosition>,
    ) -> PaneBounds {
        match self {
            Self::Floating => tile,
            Self::Card => {
                let mut rect = with_workspace_gutters(tile, workspace);
                match sidebar {
                    Some(SidebarPosition::Left) if tile.left == 0 => rect.left = 0,
                    Some(SidebarPosition::Right) if tile.right == workspace.right => {
                        rect.right = workspace.right;
                    }
                    _ => {}
                }

                rect
            }
            Self::Plain | Self::Outline => PaneBounds {
                right: tile.right - i32::from(tile.right < workspace.right),
                bottom: tile.bottom - i32::from(tile.bottom < workspace.bottom),
                ..tile
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Visible,
    Hidden,
    OnHover,
}

#[derive(Default)]
pub(crate) struct PaneViewport {
    pub(crate) size: (i32, i32),
    single_surface: bool,
    controls: (f32, f32),
}

impl PaneViewport {
    const fn bounds(&self) -> PaneBounds {
        PaneBounds::new(self.size.0, self.size.1)
    }

    fn layers(&self, layout: &Layout) -> Vec<Layer> {
        let bounds = self.bounds();
        if self.single_surface {
            layout
                .focused()
                .map(|id| Layer::single(id, bounds))
                .into_iter()
                .collect()
        } else {
            transition::settled_layers(layout, bounds)
        }
    }

    fn grid(&self, layout: &Layout, drag: Option<&PaneDrag>) -> PaneGrid {
        let layers =
            preview_layers(layout, self.bounds(), drag).unwrap_or_else(|| self.layers(layout));

        PaneGrid {
            layers,
            focus: layout.focused(),
            title_actions: title::Actions::new(layout),
        }
    }
}

fn preview_layers(
    layout: &Layout,
    area: PaneBounds,
    drag: Option<&PaneDrag>,
) -> Option<Vec<Layer>> {
    match drag {
        Some(PaneDrag::Floating(drag)) => Some(layout.layers(area, Some(drag.preview), None)),
        Some(PaneDrag::Split(drag)) => Some(layout.layers(area, None, Some(drag.preview()))),
        Some(PaneDrag::Scroll(_) | PaneDrag::Sidebar(_)) | None => None,
    }
}

struct PaneGrid {
    layers: Vec<Layer>,
    focus: Option<PaneId>,
    title_actions: title::Actions,
}

struct GridStyle {
    docked: Surface,
    header: Header,
    selected: Focus,
    unfocused: Focus,
    several: bool,
}

impl GridStyle {
    fn new(app: &Desktop, layers: &[Layer]) -> Self {
        let single_surface = app.grid.pane_viewport.single_surface;
        let several = layers.len() > 1 || layers.first().is_some_and(|layer| layer.tiles.len() > 1);
        let settings = &app.settings.config.workspace;
        let header = if !single_surface && app.sidebar.show_pane_headers(&app.settings) {
            Header::Visible
        } else if settings.reveal_header_on_hover {
            Header::OnHover
        } else {
            Header::Hidden
        };

        let cards = !single_surface && !app.settings.pane_style.compact;
        let focus_edge = several && settings.pane_focus_highlight.unwrap_or(cards);
        let docked = if cards {
            Surface::Card
        } else if focus_edge {
            Surface::Outline
        } else {
            Surface::Plain
        };

        Self {
            docked,
            header,
            selected: Focus::Selected {
                highlight: focus_edge,
            },
            unfocused: if several && app.settings.pane_style.dim_unfocused {
                Focus::Dimmed
            } else {
                Focus::Normal
            },
            several,
        }
    }

    fn measure(
        &self,
        app: &Desktop,
        workspace: PaneBounds,
        tile: Tile,
        floating: bool,
    ) -> MeasuredTile {
        let (surface, header) = if floating {
            (Surface::Floating, Header::Visible)
        } else {
            (self.docked, self.header)
        };
        let bounds = tile.bounds();
        let rect = surface.rect(
            bounds,
            workspace,
            app.sidebar.pane_sidebar_edge(&app.settings),
        );
        let under_controls = layout::logical_pixels(rect.top) < WINDOW_CONTROLS_HEIGHT
            && (!app.grid.pane_viewport.single_surface || app.sidebar.focus_mode().is_some());
        let controls = if under_controls {
            app.grid.control_overlap(workspace, rect)
        } else {
            (0., 0.)
        };
        let title_layout = header::TitleLayout::new(app, tile, rect, surface, header, controls);
        MeasuredTile {
            rect,
            surface,
            header,
            title_layout,
            controls,
            under_controls,
        }
    }
}

struct MeasuredTile {
    rect: PaneBounds,
    surface: Surface,
    header: Header,
    title_layout: header::TitleLayout,
    controls: (f32, f32),
    under_controls: bool,
}

impl MeasuredTile {
    fn viewport(&self, app: &Desktop, tile: Tile) -> content::Viewport {
        content::Viewport::new(
            app,
            tile,
            self.rect,
            self.surface,
            self.title_layout.reserved_height(self.header),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Selected { highlight: bool },
    Normal,
    Dimmed,
}

impl Focus {
    const fn is_selected(self) -> bool {
        match self {
            Self::Selected { .. } => true,
            Self::Normal | Self::Dimmed => false,
        }
    }
}

struct Cell {
    id: PaneId,
    layout: MeasuredTile,
    joined: Edges<bool>,
    title_actions: title::Actions,
    focus: Focus,
    drag_handle: bool,
    titlebar: bool,
}

fn panel(rect: PaneBounds) -> Div {
    div()
        .absolute()
        .left(px(layout::logical_pixels(rect.left)))
        .top(px(layout::logical_pixels(rect.top)))
        .w(px(layout::logical_pixels(rect.width().max(1))))
        .h(px(layout::logical_pixels(rect.height().max(1))))
}

fn joined_edges(rect: PaneBounds, floating: Option<PaneBounds>) -> Edges<bool> {
    floating.map_or_default(|group| Edges {
        left: rect.left > group.left,
        top: rect.top > group.top,
        right: rect.right < group.right,
        bottom: rect.bottom < group.bottom,
    })
}

impl Cell {
    const fn selected(&self) -> bool {
        self.focus.is_selected()
    }

    fn inner_radius(&self) -> f32 {
        if matches!(self.layout.surface, Surface::Floating | Surface::Card) {
            chrome::metrics::pane_radius(self.border())
        } else {
            0.
        }
    }

    const fn border(&self) -> f32 {
        self.layout.surface.border()
    }

    fn width(&self) -> f32 {
        layout::logical_pixels(self.layout.rect.width().max(1))
    }

    fn height(&self) -> f32 {
        layout::logical_pixels(self.layout.rect.height().max(1))
    }
}

impl Desktop {
    fn header_controls(&self, window: &Window) -> (f32, f32) {
        if self.sidebar.focus_mode().is_some() {
            return Self::focus_title_controls(window);
        }

        let right = self.settings.sidebar_on_right();
        let toggle = if self.sidebar.tabs_open() {
            0.
        } else {
            titlebar::sidebar_button_inset(window, right) + BUTTON + header::TOGGLE_GAP
        };

        if right {
            (titlebar::native_controls_width(window), toggle)
        } else {
            (toggle, 0.)
        }
    }

    pub(crate) fn cancel_pane_drag(&mut self) {
        self.grid.layout_frame = None;
        self.cancel_sidebar_resize();

        if matches!(
            self.input.drag.pane.take(),
            Some(PaneDrag::Split(_) | PaneDrag::Floating(_))
        ) {
            self.fit_drag_terminals();
        }
    }

    pub(crate) fn fit_drag_terminals(&mut self) {
        let (width, height) = self.grid.pane_viewport.size;
        let workspace = PaneBounds::new(width, height);
        self.fit_layers(
            workspace,
            &self.workspace.drag_layers(&self.input, workspace),
        );
    }

    pub(super) fn launch_grid(&self, pane: PaneId) -> Geometry {
        let Some(terminal) = self.workspace.screen(pane) else {
            return Geometry::INITIAL;
        };
        let size = self
            .visible_grid(pane)
            .or_else(|| terminal.last_queued_size())
            .unwrap_or(GridSize::INITIAL);
        terminal.geometry(size)
    }

    fn visible_grid(&self, pane: PaneId) -> Option<GridSize> {
        let (width, height) = self.grid.pane_viewport.size;
        if width <= 0 || height <= 0 {
            return None;
        }

        let workspace = self.grid.pane_viewport.bounds();
        let layers = self.grid.pane_viewport.layers(self.workspace.layout());
        let style = GridStyle::new(self, &layers);
        let (layer, &tile) = layers.iter().find_map(|layer| {
            let tile = layer.tiles.iter().find(|tile| tile.id == pane)?;
            Some((layer, tile))
        })?;

        let viewport = style
            .measure(self, workspace, tile, layer.floating.is_some())
            .viewport(self, tile);
        let size = viewport.content_size(tile);
        Some(
            self.settings
                .terminal_metrics
                .grid_size(size.width, size.height),
        )
    }

    fn fit_layers(&mut self, workspace: PaneBounds, layers: &[Layer]) {
        let style = GridStyle::new(self, layers);
        for layer in layers {
            for &tile in &layer.tiles {
                let viewport = style
                    .measure(self, workspace, tile, layer.floating.is_some())
                    .viewport(self, tile);
                if let Some(pane) = self.workspace.blocks.terminals.get_mut(&tile.id) {
                    pane.fit_terminal(tile, &self.settings.terminal_metrics, &viewport);
                }
            }
        }
    }

    pub(crate) fn measure_pane_grid(
        &mut self,
        size: (i32, i32),
        single_surface: bool,
        window: &Window,
    ) {
        if (single_surface || self.workspace.layout().single_pane(size.0))
            && matches!(
                self.input.drag.pane,
                Some(PaneDrag::Split(_) | PaneDrag::Floating(_))
            )
        {
            self.cancel_pane_drag();
        }
        if single_surface {
            self.grid.layout_frame = None;
        }

        self.grid.pane_viewport = PaneViewport {
            size,
            single_surface,
            controls: self.header_controls(window),
        };
    }

    fn prepare_grid(&mut self) -> PaneGrid {
        let grid = self
            .grid
            .pane_viewport
            .grid(self.workspace.layout(), self.input.drag.pane.as_ref());

        self.workspace.show_terminals(
            &self.settings,
            &mut self.input,
            grid.layers
                .iter()
                .flat_map(|layer| layer.tiles.iter().map(|tile| tile.id)),
        );
        self.grid
            .update_resize_hold(&mut self.workspace, &grid.layers);
        self.input.drag.pane.take_if(|drag| {
            matches!(drag, PaneDrag::Scroll(scroll) if !grid.layers
                .iter()
                .any(|layer| layer.tiles.iter().any(|tile| tile.id == scroll.pane)))
        });

        grid
    }

    pub(crate) fn pane_grid(&mut self, window: &Window, cx: &Context<Self>) -> Div {
        let ui = self.settings.ui();
        let workspace = self.grid.pane_viewport.bounds();
        let grid = self.prepare_grid();
        let style = GridStyle::new(self, &grid.layers);

        let single_surface = self.grid.pane_viewport.single_surface;

        let drag_handle = !single_surface
            && (self.workspace.has_tab_drop_targets()
                || (style.several && self.workspace.active_editor().is_some()));

        let mut frame = self.grid.pane_clock.frame(window.is_window_active());
        let background = if self.settings.pane_style.compact {
            ui.edge
        } else {
            ui.chrome
        };
        let mut floating_find = None;
        let mut body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(background));

        for layer in grid.layers {
            let floating = layer.floating.is_some();
            body = body.children(
                layer
                    .floating
                    .map(|group| chrome::floating_shadow(ui, panel(group))),
            );

            let mut resize_pane = layer
                .tiles
                .iter()
                .map(|tile| tile.id)
                .find(|id| self.workspace.panes().contains_key(id));

            for tile in layer.tiles {
                let id = tile.id;
                let measured = style.measure(self, workspace, tile, floating);
                let cell = Cell {
                    id,
                    joined: joined_edges(measured.rect, layer.floating),
                    layout: measured,
                    focus: if Some(id) == grid.focus {
                        style.selected
                    } else {
                        style.unfocused
                    },
                    drag_handle: drag_handle
                        || (!single_surface
                            && style.several
                            && self.workspace.file_block(id).is_some()),
                    title_actions: grid.title_actions,
                    titlebar: !floating && tile.bounds().top == 0,
                };

                if let Block::File(file) = self.workspace.block(id) {
                    body = body.child(cell.file(self, file, &mut frame, window, cx));
                    continue;
                }

                let mut inline_find = None;
                if cell.selected() {
                    resize_pane = Some(id);
                    match cell.prepare_find(self, cx) {
                        Some(find::Bar::Inline(bar)) => inline_find = Some(bar),
                        Some(find::Bar::Floating(bar)) => floating_find = Some(bar),
                        None => {}
                    }
                }

                let (view, pane_ui) = cell.content(self, tile, &mut frame, cx);
                body = body.child(cell.decorate(self, pane_ui, view, inline_find, window, cx));
            }

            body = self.split_handles(body, layer.dividers, cx);
            if let (Some(pane), Some(bounds)) = (resize_pane, layer.floating)
                && !matches!(self.input.drag.pane, Some(PaneDrag::Floating(_)))
                && self.workspace.can_edit_floating()
            {
                body = body.child(Self::floating_handles(pane, bounds, workspace, cx));
            }
        }

        self.grid
            .pane_clock
            .schedule(&frame, self.grid.layout_frame.as_ref(), window, cx);
        body.children(floating_find)
    }
}

impl Sidebar {
    fn pane_sidebar_edge(&self, settings: &Settings) -> Option<SidebarPosition> {
        self.tabs_open()
            .then_some(settings.config.workspace.sidebar_position)
    }

    pub(crate) fn show_pane_headers(&self, settings: &Settings) -> bool {
        settings
            .pane_style
            .headers(&settings.config.workspace, self.tabs_open())
    }
}

impl WorkspaceView {
    pub(crate) fn best_fit_axis(
        &self,
        settings: &Settings,
        sidebar: &Sidebar,
        width: i32,
        height: i32,
    ) -> SplitAxis {
        let layout = self.layout();
        let surface = if layout.focused_is_floating() {
            Surface::Floating
        } else if settings.pane_style.compact {
            Surface::Plain
        } else {
            Surface::Card
        };

        surface.best_fit_axis(
            layout,
            PaneBounds::new(width, height),
            sidebar.pane_sidebar_edge(settings),
        )
    }

    pub(crate) fn drag_layers(&self, input: &InputState, workspace: PaneBounds) -> Vec<Layer> {
        let layout = self.layout();
        preview_layers(layout, workspace, input.drag.pane.as_ref())
            .unwrap_or_else(|| transition::settled_layers(layout, workspace))
    }
}

#[cfg(test)]
mod tests {
    use super::{CursorBlink, PaneViewport, Surface, joined_edges};
    use crate::components::navigation::{PaneBounds, WORKSPACE_GUTTER};
    use crate::layout::Layout;
    use crate::theme::CursorStyle;
    use kade_config::SidebarPosition;
    use kade_protocol::api::window::SplitAxis;
    use kade_terminal::ViewportCursor;

    #[test]
    fn a_file_split_uses_the_focused_leaf_even_on_a_single_surface() {
        let viewport = PaneViewport {
            size: (1120, 720),
            ..PaneViewport::default()
        };
        let mut pane_ids = kade_client::PaneIds::new();
        let mut base = Layout::new();
        let terminal = base.add(&mut pane_ids);
        let plain = viewport.grid(&base, None);
        assert_eq!(plain.focus, Some(terminal));

        let file = base.add(&mut pane_ids);
        let split = viewport.grid(&base, None);
        assert_eq!(split.focus, Some(file));
        assert_eq!(split.layers[0].dividers.len(), 1);

        let compact = PaneViewport {
            single_surface: true,
            ..viewport
        };
        let grid = compact.grid(&base, None);
        let tiles = &grid.layers[0].tiles;
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].id, file);
        assert_eq!(tiles[0].bounds(), compact.bounds());
    }

    #[test]
    fn top_headers_align_with_the_mac_window_controls_without_moving_other_rows() {
        use crate::components::chrome::{PANE_HEADER_HEIGHT, metrics};

        for surface in [
            Surface::Plain,
            Surface::Outline,
            Surface::Card,
            Surface::Floating,
        ] {
            assert_eq!(surface.title_height(300), PANE_HEADER_HEIGHT);
            if matches!(surface, Surface::Plain | Surface::Outline) {
                let center = surface.border() + surface.title_height(0) - PANE_HEADER_HEIGHT / 2.;
                assert_eq!(center, metrics::HEADER_CENTER);
            } else {
                assert_eq!(surface.title_height(0), PANE_HEADER_HEIGHT);
            }
        }
    }

    #[test]
    fn only_siblings_in_a_floating_group_share_edges() {
        let group = PaneBounds {
            left: 85,
            top: 120,
            right: 685,
            bottom: 520,
        };
        let first = PaneBounds {
            right: 385,
            ..group
        };
        let second = PaneBounds {
            left: 385,
            top: 320,
            ..group
        };

        assert_eq!(joined_edges(first, None), gpui::Edges::default());
        assert_eq!(joined_edges(group, Some(group)), gpui::Edges::default());

        let left = joined_edges(first, Some(group));
        assert!(left.right && !left.left && !left.top && !left.bottom);

        let corner = joined_edges(second, Some(group));
        assert!(corner.left && corner.top && !corner.right && !corner.bottom);
    }

    #[test]
    fn best_fit_uses_the_longer_side_of_the_resized_pane_and_splits_a_square_right() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        let left = layout.add(&mut pane_ids);
        layout.add(&mut pane_ids);
        layout.focus_pane(left);
        let bounds = PaneBounds::new(1304, 934);

        for (width, axis) in [
            (917, SplitAxis::Vertical),
            (918, SplitAxis::Horizontal),
            (919, SplitAxis::Horizontal),
        ] {
            let divider = layout.layers(bounds, None, None)[0].dividers[0];
            layout
                .resize_divider(divider, width + WORKSPACE_GUTTER / 2)
                .unwrap();

            assert_eq!(
                Surface::Card.best_fit_axis(&layout, bounds, Some(SidebarPosition::Left)),
                axis
            );
        }
    }

    #[test]
    fn best_fit_splits_the_restored_tile_when_zoomed() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        layout.add(&mut pane_ids);
        let anchor = layout.add(&mut pane_ids);
        layout.toggle_zoom();
        assert_eq!(layout.tile(anchor, 1600, 900).unwrap().width, 1600);

        layout.add_pane_along(
            crate::test_pane(3),
            Surface::Card.best_fit_axis(&layout, PaneBounds::new(1600, 900), None),
        );

        let tile = layout.tile(crate::test_pane(3), 1600, 900).unwrap();
        assert_eq!(
            (tile.x, tile.y, tile.width, tile.height),
            (800, 450, 800, 450)
        );
    }

    #[test]
    fn repeated_best_fit_splits_follow_the_focused_tile() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        layout.add(&mut pane_ids);

        for (id, x, y) in [(2, 650, 0), (3, 650, 460), (4, 975, 460)] {
            let id = crate::test_pane(id);
            layout.add_pane_along(
                id,
                Surface::Card.best_fit_axis(&layout, PaneBounds::new(1300, 920), None),
            );

            let tile = layout.tile(id, 1300, 920).unwrap();
            assert_eq!((tile.x, tile.y), (x, y));
        }
    }

    #[test]
    fn blinking_starts_visible_after_typing_or_moving() {
        let mut blink = CursorBlink::default();
        let mut cursor = ViewportCursor {
            column: 0,
            row: 0,
            visible: true,
            style: CursorStyle::Bar,
            blinking: true,
            password_input: false,
        };

        assert_eq!(blink.phase(cursor, 701), (true, 1201));
        assert_eq!(blink.phase(cursor, 1201), (false, 1701));

        cursor.column = 1;
        assert_eq!(blink.phase(cursor, 1250), (true, 1750));
        assert_eq!(blink.phase(cursor, 1750), (false, 2250));

        blink.reset();
        assert_eq!(blink.phase(cursor, 1900), (true, 2400));
    }
}
