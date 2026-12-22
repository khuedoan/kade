use crate::components::navigation;
use crate::platform::keyboard::key_modifiers;
use crate::theme::TerminalColors;
use crate::{components as painter, layout};
use anyhow::Result;
use gpui::{Bounds, Keystroke, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, TouchPhase, px};
use kade_config::key;
use kade_config::key::option::{OptionKeyInput, OptionKeyMode};
use kade_protocol::terminal::{
    Event, Geometry, GridSize, Input, Intent, KeyAction, MouseAction, SnapshotMarker,
};
use kade_terminal as terminal_core;
pub(crate) use painter::font::FontSize;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::{Duration, Instant};
pub(crate) use terminal_core::single_char;

const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "Fira Mono"
};

fn cell_pixels(metrics: &painter::Metrics) -> (u16, u16) {
    let pixels = |value: f32| {
        u16::try_from(navigation::slots(value.round(), 1.))
            .unwrap_or(u16::MAX)
            .max(1)
    };
    (pixels(metrics.cell_width), pixels(metrics.line_height))
}

pub(crate) fn font_metrics(font_size: FontSize) -> painter::Metrics {
    let mut metrics = font_size.metrics(MONO);
    metrics.cell_width = (metrics.font_size * 1.2).round() / 2.;
    metrics.line_height = (metrics.font_size * 1.2).round();

    metrics
}

fn mouse_position(
    metrics: &painter::Metrics,
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> (f32, f32) {
    let relative = position - bounds.origin;
    (
        f32::from(relative.x) / metrics.cell_width,
        f32::from(relative.y) / metrics.line_height,
    )
}

pub(crate) enum Scroll {
    Unchanged,
    Repaint,
    Input(Input),
}

#[derive(Clone, Default)]
pub(crate) struct Frame<S = Arc<painter::Screen>> {
    pub(crate) screen: S,
    pub(crate) dimensions: GridSize,
    pub(crate) scroll_offset: f32,
}

impl Frame {
    pub(crate) fn capture(self, window: &mut gpui::Window) -> Frame<painter::Viewport> {
        Frame {
            screen: painter::Viewport::capture(self.screen, window),
            dimensions: self.dimensions,
            scroll_offset: self.scroll_offset,
        }
    }
}

impl<S: AsRef<painter::Screen>> Frame<S> {
    pub(crate) fn visible_screen(&self) -> Option<&painter::Screen> {
        let GridSize { columns, rows } = self.dimensions;
        (columns > 0 && rows > 0).then_some(self.screen.as_ref())
    }

    pub(crate) fn grid_pixels(&self, metrics: &painter::Metrics) -> gpui::Size<Pixels> {
        let GridSize { columns, rows } = self.dimensions;
        gpui::size(
            px(f32::from(columns) * metrics.cell_width),
            px(f32::from(rows) * metrics.line_height),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Replay {
    Live,
    Loading,
    FirstFrame,
}

pub(crate) struct Emulator {
    core: terminal_core::Emulator,
    last_frame: Option<Frame>,
    replay: Replay,
    awaiting_redraw: bool,

    queued_size: Option<GridSize>,
    canonical_size: bool,

    metrics: painter::Metrics,
    wheel_remainder: Option<(terminal_core::WheelMode, f32)>,
}

impl Deref for Emulator {
    type Target = terminal_core::Emulator;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl DerefMut for Emulator {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.core
    }
}

impl Emulator {
    pub(crate) fn try_new(metrics: painter::Metrics, colors: TerminalColors) -> Result<Self> {
        let mut core = terminal_core::Emulator::with_colors(colors)?;
        core.set_cursor_defaults(metrics.cursor_style, metrics.cursor_blink)?;

        Ok(Self {
            core,
            last_frame: None,
            replay: Replay::Live,
            awaiting_redraw: false,

            queued_size: None,
            canonical_size: false,

            metrics,
            wheel_remainder: None,
        })
    }

    pub(crate) fn resize(
        &mut self,
        width: f32,
        height: f32,
        metrics: &painter::Metrics,
    ) -> Result<Option<GridSize>> {
        if metrics.cursor_style != self.metrics.cursor_style
            || metrics.cursor_blink != self.metrics.cursor_blink
        {
            self.core
                .set_cursor_defaults(metrics.cursor_style, metrics.cursor_blink)?;
        }

        #[expect(
            clippy::float_cmp,
            reason = "A retained pixel offset belongs to the exact height used for the last frame"
        )]
        if metrics.line_height != self.metrics.line_height {
            self.align_scroll();
            self.wheel_remainder = None;
        }

        if cell_pixels(metrics) != cell_pixels(&self.metrics) {
            self.resend_size();
        }
        self.metrics = metrics.clone();
        let requested = metrics.grid_size(width, height);
        if !self.canonical_size {
            self.core.resize(requested)?;
        }

        Ok((self.queued_size != Some(requested)).then_some(requested))
    }

    pub(crate) fn geometry(&self, size: GridSize) -> Geometry {
        let (width, height) = cell_pixels(&self.metrics);
        let grid = Geometry::try_from(size).expect("clamped grid");
        grid.with_cells(width, height).unwrap_or(grid)
    }

    pub(crate) fn cell_at(
        &self,
        mut position: Point<Pixels>,
        bounds: Bounds<Pixels>,
    ) -> (u16, u16) {
        position.y += px(self.scroll_offset());
        self.metrics.cell_at(position, bounds)
    }

    pub(crate) const fn cancel_wheel(&mut self) {
        self.wheel_remainder = None;
    }

    pub(crate) const fn accepts_pointer(&self) -> bool {
        matches!(self.replay, Replay::Live) && self.core.render_deadline().is_none()
    }

    pub(crate) fn finish_pointer_selection(&mut self) -> bool {
        let dragged = self.core.finish_selection();
        dragged && self.accepts_pointer() && self.core.has_selection()
    }

    pub(crate) fn scroll_event(
        &mut self,
        event: &ScrollEvent,
        input_bounds: Option<Bounds<Pixels>>,
    ) -> Result<Scroll> {
        if !self.accepts_pointer() {
            return Ok(Scroll::Unchanged);
        }

        let height = self.metrics.line_height;
        let delta = event.delta.pixel_delta(px(height));
        if matches!(
            event.touch_phase,
            TouchPhase::Started | TouchPhase::Cancelled
        ) {
            self.wheel_remainder = None;
        }

        let pixels = -f32::from(delta.y);
        if event.touch_phase == TouchPhase::Cancelled
            || !pixels.is_finite()
            || pixels == 0.
            || delta.x.abs() > delta.y.abs()
        {
            return Ok(Scroll::Unchanged);
        }

        if let Some(bounds) = input_bounds
            && let Some(mode) = self.wheel_mode()?
        {
            let lines = match event.delta {
                ScrollDelta::Pixels(_) => {
                    let total = self
                        .wheel_remainder
                        .filter(|(previous, rest)| {
                            *previous == mode
                                && rest.is_sign_negative() == pixels.is_sign_negative()
                        })
                        .map_or(pixels, |(_, rest)| pixels + rest);
                    self.wheel_remainder = Some((mode, total % height));
                    layout::whole_units(total / height)
                }
                ScrollDelta::Lines(_) => {
                    self.wheel_remainder = None;
                    if pixels < 0. { -1 } else { 1 }
                }
            };
            if lines == 0 {
                return Ok(Scroll::Unchanged);
            }

            return Ok(match mode {
                terminal_core::WheelMode::Arrows => {
                    Scroll::Input(Input::Intent(Intent::ScrollArrows(lines).into()))
                }
                terminal_core::WheelMode::Mouse => Scroll::Input(self.mouse_at(
                    MouseAction::Wheel(lines),
                    event.position,
                    bounds,
                    event.modifiers,
                )),
            });
        }

        self.wheel_remainder = None;
        Ok(if self.core.scroll_pixels(pixels, height) {
            Scroll::Repaint
        } else {
            Scroll::Unchanged
        })
    }

    pub(crate) fn mouse_at(
        &self,
        action: MouseAction,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        modifiers: Modifiers,
    ) -> Input {
        Input::Intent(
            Intent::Mouse {
                action,
                position: mouse_position(&self.metrics, position, bounds),
                modifiers: key_modifiers(modifiers).bits(),
            }
            .into(),
        )
    }

    pub(crate) const fn last_queued_size(&self) -> Option<GridSize> {
        self.queued_size
    }

    pub(crate) const fn mark_size_queued(&mut self, size: GridSize) {
        self.queued_size = Some(size);
    }

    pub(crate) const fn resend_size(&mut self) {
        self.queued_size = None;
    }

    pub(crate) fn screen(&mut self) -> Result<Arc<painter::Screen>> {
        Ok(self.frame()?.screen)
    }

    pub(crate) fn last_frame(&self) -> Frame {
        self.last_frame.clone().unwrap_or_default()
    }

    pub(crate) fn waiting_for_resize(&mut self) -> bool {
        let (Some(target), Some(frame)) = (self.queued_size, &self.last_frame) else {
            return false;
        };

        self.dimensions() != target
            || self.awaiting_redraw
            || (frame.dimensions != target && self.core.synchronized_output().unwrap_or(false))
    }

    pub(crate) fn render_delay(&self) -> Option<Duration> {
        if self.replay == Replay::Loading {
            return None;
        }

        self.core
            .render_deadline()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    pub(crate) fn frame(&mut self) -> Result<Frame> {
        self.frame_at(Instant::now())
    }

    fn frame_at(&mut self, now: Instant) -> Result<Frame> {
        if self.replay == Replay::Loading {
            return Ok(self.last_frame());
        }

        let screen = match self.core.frame(now)? {
            terminal_core::FrameUpdate::Deferred(_) => return Ok(self.last_frame()),
            terminal_core::FrameUpdate::Ready(screen) => screen,
            terminal_core::FrameUpdate::Unchanged => self.core.screen()?,
        };

        let previous = self
            .last_frame
            .as_ref()
            .filter(|_| self.replay == Replay::Live);
        let screen =
            painter::Screen::new(screen, &mut self.core, previous.map(|frame| &frame.screen));

        if self.replay == Replay::FirstFrame {
            self.replay = Replay::Live;
        }

        let frame = Frame {
            screen,
            dimensions: self.dimensions(),
            scroll_offset: self.scroll_offset(),
        };
        self.last_frame = Some(frame.clone());
        self.awaiting_redraw = false;

        Ok(frame)
    }

    pub(crate) fn apply(&mut self, event: Event) -> Result<terminal_core::Update> {
        match &event {
            Event::Reset => {
                self.replay = Replay::Loading;
                self.awaiting_redraw = false;
                self.wheel_remainder = None;
            }
            Event::Output(bytes) if !bytes.is_empty() => self.awaiting_redraw = false,
            Event::Resized(grid) => {
                self.canonical_size = true;
                if self.dimensions() != GridSize::from(*grid) {
                    self.awaiting_redraw = self.core.alternate_screen()?;
                }
            }
            Event::Snapshot(
                SnapshotMarker::Screen | SnapshotMarker::History | SnapshotMarker::End,
                _,
            ) => self.canonical_size = true,
            _ => {}
        }

        let update = self.core.apply(event)?;

        if matches!(
            update,
            terminal_core::Update::Ready | terminal_core::Update::ReplayReady
        ) {
            self.replay = Replay::FirstFrame;
        }

        Ok(update)
    }
}

pub(crate) fn key_input(
    k: &Keystroke,
    action: KeyAction,
    option: Option<OptionKeyMode>,
) -> Option<Input> {
    let modifiers = key_modifiers(k.modifiers);
    let option_only = option.is_some() && k.modifiers == Modifiers::alt();
    let key = match k.key.as_str() {
        "left" if option_only => "b",
        "right" if option_only => "f",
        key => key,
    };
    let mut event = key::event(key, modifiers, action, k.key_char.clone());
    if let Some(input) = option.and_then(|mode| option_input(k, mode)) {
        match input {
            OptionKeyInput::Alt => event = key::event(&k.key, modifiers, action, None),
            OptionKeyInput::Text => {
                event.consumed_modifiers =
                    (modifiers & (key::Modifiers::ALT | key::Modifiers::SHIFT)).bits();
            }
            OptionKeyInput::InputMethod if action != KeyAction::Release => return None,
            OptionKeyInput::InputMethod => {}
        }
    } else if let (Some(text), Some(base)) = (&k.key_char, event.unshifted)
        && single_char(text) != Some(base)
    {
        let mut consumed = modifiers & key::Modifiers::SHIFT;
        if k.modifiers.alt && !text.chars().eq(base.to_uppercase()) {
            consumed |= key::Modifiers::ALT;
        }
        event.consumed_modifiers = consumed.bits();
    }
    Some(Input::Intent(Intent::Key(event).into()))
}

pub(crate) fn option_input(k: &Keystroke, mode: OptionKeyMode) -> Option<OptionKeyInput> {
    let modifiers = k.modifiers;
    (modifiers.alt
        && !modifiers.control
        && !modifiers.platform
        && !modifiers.function
        && single_char(&k.key).is_some())
    .then(|| mode.input(k.key_char.as_deref().unwrap_or_default()))
}
