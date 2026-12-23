use super::SettingsView;
use crate::{components, settings};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Task, Window, canvas, div, px, rgb, size};
use kade_config::Terminal;
use kade_config::theme::{CursorEffect, CursorEffectMotion, Scheme, TerminalColors};
use kade_terminal::{Emulator, Error};
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Preview {
    terminal: Option<Emulator>,
    screen: Option<Arc<components::Screen>>,
    motion: Option<Motion>,
}

struct Motion {
    started: Instant,
    step: u8,
    timer: Option<Task<()>>,
}

impl Preview {
    pub(super) fn render(
        &mut self,
        scheme: &Scheme,
        terminal: &Terminal,
        window: &mut Window,
        cx: &Context<SettingsView>,
    ) -> AnyElement {
        let colors = &scheme.terminal;
        let ui = scheme.ui;
        let effect = terminal.cursor_effect;
        let motion = if cx.reduce_motion() {
            CursorEffectMotion::Static
        } else {
            terminal.cursor_effect_motion
        };
        let now_ms = self.update_motion(effect, motion, window, cx);
        let Ok(screen) = self.screen(colors) else {
            return div()
                .text_color(rgb(ui.error))
                .child("Terminal preview unavailable.")
                .into_any_element();
        };
        let metrics = settings::metrics_at_size(terminal, None);
        let height = (metrics.line_height * 5.).max(100.);
        let viewport = components::Viewport::capture(Arc::clone(&screen), window);
        let style = components::PaneStyle {
            background: components::PaneBackground::Transparent,
            cursor: (effect == CursorEffect::Off)
                .then_some(components::PaneCursor::Active(metrics.cursor_style)),
            ..Default::default()
        };

        let cursor_metrics = metrics.clone();
        div()
            .id("settings-terminal-preview")
            .debug_selector(|| "settings-terminal-preview".to_owned())
            .border_1()
            .border_color(rgb(ui.edge))
            .bg(rgb(colors.background))
            .rounded_md()
            .p_3()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if effect == CursorEffect::Off {
                            return None;
                        }
                        let cursor = components::Cursor::locate(
                            &screen,
                            bounds.origin,
                            components::PaneCursor::Active(cursor_metrics.cursor_style),
                            &cursor_metrics,
                            false,
                        )?;
                        components::CursorDecoration::prepare(
                            cursor,
                            effect,
                            motion,
                            bounds,
                            size(
                                px(cursor_metrics.cell_width),
                                px(cursor_metrics.line_height),
                            ),
                            now_ms,
                            window,
                        )
                    },
                    move |bounds, decoration, window, cx| {
                        components::paint(ui, &viewport, bounds, style, &metrics, window, cx);
                        if let Some(decoration) = decoration {
                            decoration.paint(viewport.as_ref(), &metrics, window, cx);
                        }
                    },
                )
                .w_full()
                .h(px(height)),
            )
            .into_any_element()
    }

    pub(super) fn stop(&mut self) {
        if self.motion.take().is_some()
            && let Some(terminal) = &mut self.terminal
        {
            drop(terminal.feed(b"\x1b[5;5H"));
        }
    }

    fn update_motion(
        &mut self,
        effect: CursorEffect,
        motion: CursorEffectMotion,
        window: &Window,
        cx: &Context<SettingsView>,
    ) -> u64 {
        if motion == CursorEffectMotion::Static
            || matches!(
                effect,
                CursorEffect::Off | CursorEffect::Glow | CursorEffect::Gradient
            )
            || !window.is_visible()
        {
            self.stop();
            return 0;
        }

        let now = cx.background_executor().now();
        let playback = self.motion.get_or_insert(Motion {
            started: now,
            step: 0,
            timer: None,
        });
        if playback.timer.is_none() {
            let tick = cx.background_executor().timer(Duration::from_millis(360));
            playback.timer = Some(cx.spawn(async move |view, cx| {
                tick.await;
                drop(view.update(cx, |view, cx| {
                    view.preview.advance();
                    cx.notify();
                }));
            }));
        }
        u64::try_from(now.saturating_duration_since(playback.started).as_millis())
            .unwrap_or(u64::MAX)
    }

    fn advance(&mut self) {
        let (Some(motion), Some(terminal)) = (&mut self.motion, &mut self.terminal) else {
            return;
        };
        motion.timer = None;
        motion.step = (motion.step + 1) % 6;
        let column = 5 + motion.step.min(6 - motion.step);
        drop(terminal.feed(format!("\x1b[5;{column}H").as_bytes()));
    }

    fn screen(&mut self, colors: &TerminalColors) -> Result<Arc<components::Screen>, Error> {
        if self.terminal.is_none() {
            let mut terminal = Emulator::with_colors(colors.clone())?;
            let mut sample =
                String::from("\x1b[32m~\x1b[0m $ kade ls\r\n\x1b[34m2\x1b[0m sessions\r\n");
            for index in 0..16 {
                write!(sample, "\x1b[48;5;{index}m ").expect("format ANSI sample");
                if matches!(index, 7 | 15) {
                    sample.push_str("\x1b[0m\r\n");
                }
            }
            sample.push_str("\x1b[32m~\x1b[0m $ ");
            drop(terminal.feed(sample.as_bytes()));
            terminal.start_selection(2, 1, false)?;
            terminal.extend_selection(9, 1)?;
            self.terminal = Some(terminal);
        }
        let terminal = self
            .terminal
            .as_mut()
            .expect("preview terminal initialized");
        terminal.set_colors(colors)?;
        let screen = components::Screen::new(terminal.screen()?, terminal, self.screen.as_ref());
        self.screen = Some(Arc::clone(&screen));
        Ok(screen)
    }
}

#[cfg(test)]
mod tests {
    use super::Preview;
    use kade_config::theme::TerminalColors;

    #[test]
    fn live_preview_recolors_ansi_cells_and_the_current_selection() -> anyhow::Result<()> {
        let mut preview = Preview::default();
        let mut colors = TerminalColors::default();
        let before = preview.screen(&colors)?;
        colors.palette.insert(12, 0x12_34_56);
        colors.selection_background = 0x41_52_63;
        colors.cursor = 0x71_82_93;
        let after = preview.screen(&colors)?;

        assert!(
            after
                .paint_spans(false)
                .any(|(row, span)| row == 3 && span.bg == 0x12_34_56)
        );
        assert!(
            after
                .paint_spans(false)
                .any(|(row, span)| row == 1 && span.bg == 0x41_52_63)
        );
        assert_eq!(after.cursor_color, 0x71_82_93);
        assert!(!before.spans().any(|span| span.bg == 0x12_34_56));
        Ok(())
    }
}
