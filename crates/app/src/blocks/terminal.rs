pub(crate) mod copy_mode;
mod directory;
pub(crate) mod ime;
pub(crate) mod insert;
pub(crate) mod pane;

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
        let delta = event.delta.pixel_delta(
            px(height),
            input_bounds.map_or_else(
                || self.last_frame().grid_pixels(&self.metrics),
                |bounds| bounds.size,
            ),
        );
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
                ScrollDelta::Pixels(_) | ScrollDelta::Pages(_) => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use kade_config::theme::{DARK, DARK_ANSI};
    use kade_terminal::{CellSize, Engine};

    #[test]
    fn host_encodes_layout_text_and_only_reports_requested_releases() -> Result<()> {
        let mut host = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        let mut stroke = Keystroke::parse("shift-2")?;
        stroke.key_char = Some("\"".into());
        let intent = |action| {
            let Some(Input::Intent(view)) = key_input(&stroke, action, None) else {
                panic!("expected a key")
            };
            view.intent
        };
        let press = intent(KeyAction::Press);
        let release = intent(KeyAction::Release);
        let Intent::Key(event) = &press else {
            panic!("expected a key")
        };
        assert_eq!(event.unshifted, Some('2'));
        assert_eq!(event.consumed_modifiers, key::Modifiers::SHIFT.bits());
        assert_eq!(host.admit(press)?.unwrap(), b"\"");
        drop(host.feed(b"\x1b[>31u"));
        assert_eq!(host.admit(release)?.unwrap(), b"\x1b[50:34;2:3u");
        drop(host.feed(b"\x1b[<u"));
        assert_eq!(host.admit(intent(KeyAction::Release))?, Some(Vec::new()));
        Ok(())
    }

    #[test]
    fn option_key_modes_encode_alt_or_layout_text() -> Result<()> {
        use kade_config::key::option::AppleKeyboardLayout;
        use kade_config::key::option::OptionKeyBehavior::{
            Alt, Automatic, LeftAlt, RightAlt, Text,
        };
        use kade_config::key::option::OptionKeySides::{Both, Left, Right, Unknown};

        let mut host = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        for (layout, chord, text, alt_bytes, fallback_bytes) in [
            (
                "com.apple.keylayout.US",
                "alt-b",
                "∫",
                b"\x1bb".as_slice(),
                b"\x1bb".as_slice(),
            ),
            ("com.apple.keylayout.German", "alt-5", "[", b"\x1b5", b"["),
        ] {
            for (behavior, sides, expected) in [
                (Automatic, Unknown, fallback_bytes),
                (Alt, Unknown, alt_bytes),
                (Text, Unknown, text.as_bytes()),
                (LeftAlt, Left, alt_bytes),
                (LeftAlt, Right, text.as_bytes()),
                (RightAlt, Left, text.as_bytes()),
                (RightAlt, Right, alt_bytes),
                (LeftAlt, Both, alt_bytes),
                (RightAlt, Both, alt_bytes),
                (LeftAlt, Unknown, fallback_bytes),
                (RightAlt, Unknown, fallback_bytes),
            ] {
                let mut stroke = Keystroke::parse(chord)?;
                stroke.key_char = Some(text.into());
                let mode =
                    Some(behavior.resolve(AppleKeyboardLayout::from_input_source(layout), sides));
                let Some(Input::Intent(press)) = key_input(&stroke, KeyAction::Press, mode) else {
                    panic!("expected a key");
                };
                let Some(Input::Intent(release)) = key_input(&stroke, KeyAction::Release, mode)
                else {
                    panic!("expected a key release");
                };
                let (Intent::Key(down), Intent::Key(up)) = (&press.intent, &release.intent) else {
                    panic!("expected terminal key events");
                };
                println!(
                    "OPTION-SIDES {}",
                    serde_json::to_string(&(
                        behavior,
                        format!("{sides:?}"),
                        layout,
                        chord,
                        down,
                        up
                    ))?
                );
                assert_eq!(
                    host.admit(press.intent)?.as_deref(),
                    Some(expected),
                    "{behavior:?} {sides:?} {layout}"
                );
                assert_eq!(host.admit(release.intent)?, Some(Vec::new()));
            }
        }

        let mut stroke = Keystroke::parse("alt-b")?;
        stroke.key_char = Some("∫".into());
        drop(host.feed(b"\x1b[>31u"));
        let selected = LeftAlt.resolve(AppleKeyboardLayout::Us, Left);
        let Some(Input::Intent(release)) = key_input(&stroke, KeyAction::Release, Some(selected))
        else {
            panic!("expected an Alt release");
        };
        assert_eq!(host.admit(release.intent)?.unwrap(), b"\x1b[98;3:3u");
        Ok(())
    }

    #[test]
    fn only_the_layout_text_side_leaves_a_dead_key_to_the_input_method() -> Result<()> {
        use kade_config::key::option::{AppleKeyboardLayout, OptionKeyBehavior, OptionKeySides};

        let stroke = Keystroke::parse("alt-e")?;
        let layout = AppleKeyboardLayout::Us;
        let behavior = OptionKeyBehavior::LeftAlt;
        let text = behavior.resolve(layout, OptionKeySides::Right);
        let alt = behavior.resolve(layout, OptionKeySides::Left);
        assert!(
            key_input(&stroke, KeyAction::Press, Some(text)).is_none(),
            "the text side leaves the dead key to the input method"
        );
        let Some(Input::Intent(input)) = key_input(&stroke, KeyAction::Press, Some(alt)) else {
            panic!("expected an Alt chord");
        };
        let host = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        assert_eq!(
            host.admit(input.intent)?.unwrap(),
            b"\x1be",
            "the Alt side sends Escape and the base key"
        );
        Ok(())
    }

    fn pixels(x: f32, y: f32) -> ScrollEvent {
        ScrollEvent {
            delta: ScrollDelta::Pixels(gpui::point(px(x), px(y))),
            ..ScrollEvent::default()
        }
    }

    #[test]
    fn precise_history_scroll_follows_the_pointer_at_any_font_size() -> Result<()> {
        for size in [9, 12, 21] {
            let metrics = font_metrics(FontSize::from_points(size));
            let height = metrics.line_height;
            let mut pane = Emulator::try_new(metrics, TerminalColors::default())?;
            pane.core.resize(GridSize {
                columns: 30,
                rows: 3,
            })?;
            pane.feed(b"a\r\nb\r\nc\r\nd\r\ne");
            let bounds = Bounds::default();

            assert!(matches!(
                pane.scroll_event(&pixels(8., 1.), Some(bounds))?,
                Scroll::Unchanged
            ));
            assert_eq!(pane.scroll_position()?, (2, 2));

            assert!(matches!(
                pane.scroll_event(&pixels(0., 1.), Some(bounds))?,
                Scroll::Repaint
            ));
            pane.screen()?;

            let hit = |y| pane.cell_at(gpui::point(px(0.), px(y)), bounds).1;
            assert_eq!(hit(0.5), 0);
            assert_eq!(hit(1.5), 1);
            assert_eq!(hit(height.mul_add(2., 2.)), 3);

            assert!(matches!(
                pane.scroll_event(&pixels(0., -1.), None)?,
                Scroll::Repaint
            ));
            assert!(matches!(
                pane.scroll_event(&pixels(0., -1.), None)?,
                Scroll::Unchanged
            ));
            assert_eq!(pane.scroll_offset(), 0.);
        }

        Ok(())
    }

    #[test]
    fn fractional_wheel_events_move_the_same_distance_as_one_notch() -> Result<()> {
        let metrics = font_metrics(FontSize::from_points(14));
        let mut pane = Emulator::try_new(metrics, TerminalColors::default())?;
        pane.core.resize(GridSize {
            columns: 30,
            rows: 3,
        })?;
        pane.feed(b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\r\nh\r\ni");
        assert_eq!(pane.scroll_position()?, (6, 6));

        // Wayland can split a 120-unit wheel notch into twelve 10-unit events.
        for (count, lines) in [(12, 0.25), (6, 0.5), (4, 0.75), (1, 3.)] {
            let wheel = ScrollEvent {
                delta: ScrollDelta::Lines(gpui::point(0., lines)),
                ..ScrollEvent::default()
            };

            for _ in 0..count {
                assert!(matches!(pane.scroll_event(&wheel, None)?, Scroll::Repaint));
            }
            assert_eq!(pane.scroll_position()?, (3, 6));
            assert_eq!(pane.scroll_offset(), 0.);

            let down = ScrollEvent {
                delta: ScrollDelta::Lines(gpui::point(0., -3.)),
                ..ScrollEvent::default()
            };
            pane.scroll_event(&down, None)?;
            assert_eq!(pane.scroll_position()?, (6, 6));
        }

        Ok(())
    }

    #[test]
    fn precise_application_wheel_reports_whole_ticks_only() -> Result<()> {
        let metrics = font_metrics(FontSize::default());
        let height = metrics.line_height;
        let mut pane = Emulator::try_new(metrics, TerminalColors::default())?;
        let bounds = Some(Bounds::default());

        for (mode, mouse) in [
            ("\x1b[?1049h\x1b[?1007h", false),
            ("\x1b[?1000h\x1b[?1006h", true),
        ] {
            pane.feed(mode.as_bytes());
            let report = |scroll| match scroll {
                Scroll::Input(Input::Intent(view)) => match view.intent {
                    Intent::ScrollArrows(lines) if !mouse => lines,
                    Intent::Mouse {
                        action: MouseAction::Wheel(lines),
                        ..
                    } if mouse => lines,
                    _ => panic!("expected wheel steps"),
                },
                Scroll::Unchanged => 0,
                _ => panic!("unexpected application wheel input"),
            };
            let mut scroll = |distance| -> Result<i32> {
                Ok(report(pane.scroll_event(&pixels(0., distance), bounds)?))
            };

            assert_eq!(scroll(height - 1.)?, 0);
            assert_eq!(scroll(1.)?, -1);
            assert_eq!(scroll(-2.)?, 0);
            assert_eq!(scroll(2.)?, 0);
            assert_eq!(scroll(height.mul_add(-2., -0.5))?, 2);
            assert_eq!(scroll(height)?, -1);
            assert_eq!(scroll(height - 1.)?, 0);

            pane.cancel_wheel();
            assert!(matches!(
                pane.scroll_event(&pixels(0., 1.), bounds)?,
                Scroll::Unchanged
            ));

            let notch = ScrollEvent {
                delta: ScrollDelta::Lines(gpui::point(0., 3.)),
                ..ScrollEvent::default()
            };
            assert_eq!(report(pane.scroll_event(&notch, bounds)?), -1);

            assert!(matches!(
                pane.scroll_event(&pixels(0., 2.), bounds)?,
                Scroll::Unchanged
            ));
        }

        Ok(())
    }

    #[test]
    fn resize_stays_pending_until_it_is_queued() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;

        let requested = terminal
            .resize(850., 380., &font_metrics(FontSize::default()))?
            .unwrap();
        assert_eq!(
            terminal.resize(850., 380., &font_metrics(FontSize::default()))?,
            Some(requested)
        );

        let latest = terminal
            .resize(425., 380., &font_metrics(FontSize::default()))?
            .unwrap();
        assert_ne!(latest, requested);
        assert_eq!(
            terminal.resize(425., 380., &font_metrics(FontSize::default()))?,
            Some(latest)
        );

        terminal.mark_size_queued(latest);
        assert_eq!(
            terminal.resize(425., 380., &font_metrics(FontSize::default()))?,
            None
        );

        Ok(())
    }

    #[test]
    fn a_resized_editor_is_ready_after_the_first_complete_redraw() -> Result<()> {
        let original = GridSize {
            columns: 75,
            rows: 46,
        };
        let short = GridSize {
            columns: 75,
            rows: 21,
        };

        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        terminal.apply(Event::Resized(original.try_into().unwrap()))?;
        terminal.apply(Event::Output(b"\x1b[?1049hstatus".to_vec()))?;
        let previous = terminal.frame()?;
        terminal.mark_size_queued(original);
        assert!(!terminal.waiting_for_resize());

        terminal.mark_size_queued(short);
        assert!(terminal.waiting_for_resize());
        terminal.apply(Event::Resized(short.try_into().unwrap()))?;
        assert!(terminal.waiting_for_resize());

        terminal.apply(Event::Output(b"\x1b[?2026h\x1b[2J".to_vec()))?;
        assert!(terminal.waiting_for_resize());
        assert!(Arc::ptr_eq(&terminal.last_frame().screen, &previous.screen));

        terminal.apply(Event::Output(b"\x1b[21;1Hready\x1b[?2026l".to_vec()))?;
        assert!(!terminal.waiting_for_resize());
        assert_eq!(terminal.frame()?.dimensions, short);

        terminal.apply(Event::Output(b"\x1b[?1049l".to_vec()))?;
        terminal.mark_size_queued(original);
        terminal.apply(Event::Resized(original.try_into().unwrap()))?;
        assert!(!terminal.waiting_for_resize());

        Ok(())
    }

    #[test]
    fn restored_editor_keeps_its_cursor_through_font_zoom_and_resize() -> Result<()> {
        use kade_config::theme::CursorStyle::{Bar, Block, Underline};
        use kade_protocol::terminal::{Decoder, snapshot_spans};

        let mut host = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        drop(host.feed(b"\x1b[6 q\x1b[?1049h\x1b[2 q"));
        let bytes = host.snapshot()?;

        let metrics = font_metrics(FontSize::from_points(12));
        let mut client = Emulator::try_new(metrics.clone(), TerminalColors::default())?;
        client.apply(Event::Reset)?;

        let mut decoder = Decoder::default();
        let mut start = 0;
        for (end, op) in snapshot_spans(&bytes).expect("valid snapshot") {
            assert!(decoder.receive(b'k', bytes[start..end].to_vec())?.is_none());
            client.apply(decoder.receive(op, vec![])?.expect("snapshot record"))?;
            start = end;
        }

        let original = client.frame()?;
        assert_eq!(original.screen.cursor.unwrap().style, Block);

        let mut zoom = font_metrics(FontSize::from_points(20));
        zoom.cursor_style = Underline;
        let size = original.grid_pixels(&metrics);
        let requested = client
            .resize(size.width.into(), size.height.into(), &zoom)?
            .expect("zoom requests a smaller grid");
        assert!(requested.rows < 24 && requested.columns < 80);

        client.mark_size_queued(requested);
        client.apply(Event::Resized(requested.try_into().unwrap()))?;
        client.apply(Event::Output(b"\x1b[?2026h\x1b[?25l\x1b[3;5H".to_vec()))?;
        assert!(client.waiting_for_resize());
        assert!(Arc::ptr_eq(&client.screen()?, &original.screen));

        client.apply(Event::Output(b"\x1b[?25h\x1b[?2026l".to_vec()))?;
        assert!(!client.waiting_for_resize());

        let resized = client.frame()?;
        assert_eq!(resized.dimensions, requested);
        let cursor = resized.screen.cursor.expect("editor cursor");
        assert!(cursor.visible);
        assert_eq!((cursor.column, cursor.row, cursor.style), (4, 2, Block));
        assert_eq!(resized.screen.cursor_bounds(), Some((4, 1)));

        for (sequence, style) in [
            ("\x1b[6 q", Bar),
            ("\x1b[4 q", Underline),
            ("\x1b[?1049l", Bar),
            ("\x1b[0 q", Underline),
        ] {
            client.apply(Event::Output(sequence.as_bytes().to_vec()))?;
            assert_eq!(
                client.screen()?.cursor.unwrap().style,
                style,
                "{sequence:?}"
            );
        }

        Ok(())
    }

    #[test]
    fn restore_before_the_first_zoom_frame_waits_for_the_original_grid() -> Result<()> {
        let normal = GridSize {
            columns: 75,
            rows: 46,
        };
        let wide = GridSize {
            columns: 155,
            rows: 46,
        };

        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        terminal.apply(Event::Resized(normal.try_into().unwrap()))?;
        terminal.apply(Event::Output(b"\x1b[?1049hstatus".to_vec()))?;
        let original = terminal.frame()?;

        terminal.mark_size_queued(wide);
        terminal.apply(Event::Resized(wide.try_into().unwrap()))?;
        terminal.mark_size_queued(normal);
        assert!(terminal.waiting_for_resize());
        terminal.apply(Event::Output(b"wide".to_vec()))?;
        assert!(terminal.waiting_for_resize());

        terminal.apply(Event::Resized(normal.try_into().unwrap()))?;
        assert!(terminal.waiting_for_resize());
        assert!(Arc::ptr_eq(&terminal.last_frame().screen, &original.screen));

        terminal.apply(Event::Output(b"restored".to_vec()))?;
        assert!(!terminal.waiting_for_resize());

        Ok(())
    }

    #[test]
    fn releasing_a_selection_during_redraw_cannot_copy_it_on_a_later_click() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        terminal.apply(Event::Output(b"selected".to_vec()))?;
        terminal.start_selection(0, 0, false)?;
        assert!(terminal.extend_selection(7, 0)?);
        terminal.frame()?;

        terminal.apply(Event::Output(b"\x1b[?2026h".to_vec()))?;
        assert!(!terminal.finish_pointer_selection());

        terminal.apply(Event::Output(b"\x1b[?2026l".to_vec()))?;
        terminal.frame()?;
        assert!(terminal.has_selection());
        assert!(!terminal.finish_pointer_selection());

        Ok(())
    }

    #[test]
    fn synchronized_output_keeps_partial_redraws_off_screen() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        terminal.apply(Event::Output(b"old".to_vec()))?;
        let previous = terminal.screen()?;

        terminal.apply(Event::Output(b"\x1b[?2026h\x1b[2J\rnew".to_vec()))?;
        assert!(Arc::ptr_eq(&terminal.screen()?, &previous));
        let reply = terminal.apply(Event::Output(b" text\x1b[6n".to_vec()))?;
        assert!(matches!(reply, terminal_core::Update::Paint(out) if !out.is_empty()));
        assert!(Arc::ptr_eq(&terminal.screen()?, &previous));

        terminal.apply(Event::Output(b"\x1b[?2026l".to_vec()))?;
        assert!(
            terminal
                .screen()?
                .spans()
                .any(|span| span.text == "new text")
        );

        Ok(())
    }

    #[test]
    fn synchronized_output_expires_and_allows_another_update() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        terminal.apply(Event::Output(b"\x1b[?2026hfirst".to_vec()))?;
        terminal.frame()?;
        assert!(terminal.render_delay().is_some());

        terminal.frame_at(terminal.core.render_deadline().unwrap())?;
        let previous = terminal.screen()?;
        assert_eq!(terminal.render_delay(), None);
        assert!(previous.spans().any(|span| span.text == "first"));

        terminal.apply(Event::Output(b"\x1b[?2026hsecond".to_vec()))?;
        assert!(Arc::ptr_eq(&terminal.screen()?, &previous));

        let grid = GridSize {
            columns: 40,
            rows: 3,
        };
        terminal.apply(Event::Resized(grid.try_into().unwrap()))?;
        assert_eq!(terminal.frame()?.dimensions, grid);
        assert_eq!(terminal.render_delay(), None);

        Ok(())
    }

    #[test]
    fn synchronized_output_rearms_without_exposing_a_partial_frame() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        terminal.apply(Event::Output(b"old".to_vec()))?;
        let previous = terminal.screen()?;

        terminal.apply(Event::Output(
            b"\x1b[?2026h\r\x1b]8;;https://example.org/new\x07new\x1b]8;;\x07".to_vec(),
        ))?;
        assert!(!terminal.accepts_pointer());

        let deadline = terminal.core.render_deadline().unwrap();
        terminal.apply(Event::Output(b"\x1b[?2026l\x1b[?2026h".to_vec()))?;
        assert!(Arc::ptr_eq(&terminal.screen()?, &previous));
        assert!(terminal.core.render_deadline().unwrap() >= deadline);
        assert!(!terminal.accepts_pointer());

        terminal.apply(Event::Output(b"\x1b[?2026l".to_vec()))?;
        assert!(!terminal.accepts_pointer());

        terminal.frame()?;
        assert!(terminal.accepts_pointer());
        assert!(terminal.link_at(0, 0).is_some());

        Ok(())
    }

    #[test]
    fn synchronized_output_survives_replay_and_ends_on_local_resize() -> Result<()> {
        let metrics = font_metrics(FontSize::default());
        let mut terminal = Emulator::try_new(metrics.clone(), TerminalColors::default())?;

        terminal.apply(Event::Output(b"\x1b[?2026hfirst".to_vec()))?;
        terminal.resize(565., 420., &metrics)?;
        let previous = terminal.screen()?;
        assert!(terminal.accepts_pointer());

        terminal.apply(Event::Reset)?;
        terminal.apply(Event::Replay(b"\x1b[?2026hsecond".to_vec()))?;
        assert!(Arc::ptr_eq(&terminal.screen()?, &previous));
        assert_eq!(terminal.render_delay(), None);

        terminal.apply(Event::Snapshot(SnapshotMarker::ReplayReady, Vec::new()))?;
        assert!(Arc::ptr_eq(&terminal.screen()?, &previous));
        assert!(terminal.render_delay().is_some());

        terminal.apply(Event::Output(b"\x1b[?2026l".to_vec()))?;
        assert!(terminal.screen()?.spans().any(|span| span.text == "second"));

        Ok(())
    }

    #[test]
    fn first_attachment_does_not_flash_an_incomplete_replay() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;

        terminal.apply(Event::Reset)?;
        terminal.apply(Event::Replay(b"partial".to_vec()))?;
        assert!(terminal.frame()?.visible_screen().is_none());
        assert!(terminal.screen()?.spans().next().is_none());

        terminal.apply(Event::Replay(b" screen".to_vec()))?;
        terminal.apply(Event::Snapshot(SnapshotMarker::ReplayReady, Vec::new()))?;
        let ready = terminal.frame()?;
        assert_eq!(
            ready.visible_screen().unwrap().grid_text(),
            "partial screen"
        );

        Ok(())
    }

    #[test]
    fn replay_of_a_wider_screen_does_not_extend_a_partial_row() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        let band = b"\x1b[?1049h\x1b[48;2;17;140;233m1234567890\x1b[0m".to_vec();

        terminal.apply(Event::Resized(
            GridSize {
                columns: 10,
                rows: 4,
            }
            .try_into()
            .unwrap(),
        ))?;
        terminal.apply(Event::Output(band.clone()))?;
        let previous = terminal.screen()?;

        terminal.apply(Event::Reset)?;
        let wide = GridSize {
            columns: 13,
            rows: 4,
        };
        terminal.apply(Event::Resized(wide.try_into().unwrap()))?;
        terminal.apply(Event::Replay(band.clone()))?;
        assert_eq!(terminal.screen()?, previous);
        terminal.apply(Event::Snapshot(SnapshotMarker::ReplayReady, Vec::new()))?;

        let mut fresh =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        fresh.apply(Event::Resized(wide.try_into().unwrap()))?;
        fresh.apply(Event::Output(band))?;
        assert_eq!(terminal.screen()?, fresh.screen()?);

        Ok(())
    }

    #[test]
    fn terminal_preserves_its_visible_screen_until_replay_is_ready() -> Result<()> {
        let mut terminal =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        let original = GridSize {
            columns: 40,
            rows: 3,
        };

        terminal.apply(Event::Resized(original.try_into().unwrap()))?;
        terminal.apply(Event::Output(
            b"first\r\nsecond\r\nthird\r\nprevious screen".to_vec(),
        ))?;

        let height = terminal.metrics.line_height;
        assert!(terminal.scroll_pixels(-1., height));
        let previous = terminal.frame()?;
        assert_eq!(previous.scroll_offset, height - 1.);
        assert_eq!(previous.dimensions, original);

        assert!(terminal.accepts_pointer());
        terminal.apply(Event::Reset)?;
        assert_eq!(terminal.screen()?, previous.screen);

        let replacement = GridSize {
            columns: 48,
            rows: 6,
        };
        terminal.apply(Event::Resized(replacement.try_into().unwrap()))?;
        terminal.apply(Event::Replay(
            b"\x1b]8;;https://example.org/new\x07replacement\x1b]8;;\x07".to_vec(),
        ))?;
        assert!(!terminal.accepts_pointer());
        assert!(matches!(
            terminal.scroll_event(&pixels(0., 10.), None)?,
            Scroll::Unchanged
        ));

        let held = terminal.frame()?;
        assert_eq!(held.screen, previous.screen);
        assert_eq!(held.dimensions, previous.dimensions);
        assert_eq!(held.scroll_offset, previous.scroll_offset);

        terminal.apply(Event::Snapshot(SnapshotMarker::ReplayReady, Vec::new()))?;
        assert!(!terminal.accepts_pointer());
        assert_eq!(terminal.frame()?.dimensions, replacement);
        assert!(terminal.accepts_pointer());
        assert!(terminal.link_at(0, 0).is_some());
        assert_eq!(terminal.frame()?.scroll_offset, 0.);
        assert!(
            terminal
                .screen()?
                .spans()
                .any(|span| span.text == "replacement")
        );

        Ok(())
    }

    #[test]
    fn terminal_accepts_live_output_before_snapshot_history_finishes() -> Result<()> {
        use kade_protocol::terminal::snapshot_spans;

        let grid = GridSize {
            columns: 42,
            rows: 10,
        };
        let mut host = Engine::try_new(grid, CellSize::default())?;
        for index in 0..1500 {
            drop(host.feed(format!("line {index}\r\n").as_bytes()));
        }

        drop(host.feed(b"\x1b[?1049h\x1b[?2004hALT\xc3"));
        let snapshot = host.snapshot()?;
        let records = snapshot_spans(&snapshot).expect("known snapshot format");
        assert!(records.iter().any(|(_, marker)| *marker == b'p'));

        let mut client =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        client.feed(b"previous screen");
        let previous = client.screen()?;
        client.apply(Event::Reset)?;
        assert_eq!(client.screen()?, previous);

        let mut start = 0;
        for (end, marker) in records {
            let marker = match marker {
                b'r' => SnapshotMarker::Screen,
                b'p' => SnapshotMarker::History,
                b'd' => SnapshotMarker::End,
                _ => unreachable!(),
            };
            client.apply(Event::Snapshot(marker, snapshot[start..end].to_vec()))?;

            if marker == SnapshotMarker::Screen {
                assert_eq!(client.dimensions(), grid);
                assert!(
                    client
                        .screen()?
                        .spans()
                        .any(|span| span.text.contains("ALT"))
                );

                client.feed(b"\xa9");
                assert!(
                    client
                        .screen()?
                        .spans()
                        .any(|span| span.text.contains("ALTé"))
                );
                assert_eq!(client.paste("hello")?, b"\x1b[200~hello\x1b[201~");
            }

            start = end;
        }

        client.feed(b"\x1b[?1049l");
        client.scroll(-2000);
        assert!(
            client
                .screen()?
                .spans()
                .any(|span| span.text.contains("line 0"))
        );

        Ok(())
    }

    #[test]
    fn terminal_replays_vt_and_encodes_paste() -> Result<()> {
        let mut term =
            Emulator::try_new(font_metrics(FontSize::default()), TerminalColors::default())?;
        term.feed(b"old\r\x1b[2K\x1b[31mred\x1b[0m");
        let line = term.screen()?;
        assert!(
            line.spans()
                .any(|s| s.text == "red" && s.fg == DARK_ANSI[1])
        );
        assert_eq!(line.background, DARK.canvas);
        assert_eq!(line.cursor_color, TerminalColors::default().cursor);

        term.feed(b"\r\x1b[2K\x1b[38;5;12mblue\x1b[38;2;18;52;86mcustom");
        let line = term.screen()?;
        assert!(
            line.spans()
                .any(|s| s.text == "blue" && s.fg == DARK_ANSI[12])
        );
        assert!(
            line.spans()
                .any(|s| s.text == "custom" && s.fg == 0x12_34_56)
        );
        assert!(!line.spans().any(|s| s.text.contains("old")));

        term.feed(b"\x1b[?2004h");
        assert_eq!(term.paste("hello")?, b"\x1b[200~hello\x1b[201~");
        assert_eq!(
            terminal_core::Emulator::quote_file_paths(&[
                "/tmp/report's data".into(),
                "/tmp/$(date)".into()
            ])?,
            "'/tmp/report'\\''s data' '/tmp/$(date)'"
        );
        terminal_core::Emulator::quote_file_paths(&["/tmp/name\ncommand".into()]).unwrap_err();

        let metrics = font_metrics(FontSize::default());
        assert_eq!(
            term.resize(
                60. * metrics.cell_width,
                12. * metrics.line_height,
                &metrics
            )?,
            Some(GridSize {
                columns: 60,
                rows: 12
            })
        );

        Ok(())
    }
}
