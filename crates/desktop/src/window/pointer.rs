use super::Desktop;
use crate::actions::FileEntry;
use crate::blocks::preview::PreviewRequest;
use crate::blocks::terminal::{Emulator, Scroll};
use crate::workspace::drag;
use crate::workspace::drag::PaneDrag;
use gpui::{
    Bounds, Context, Div, InteractiveElement as _, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
};
use kade_client::PaneId;
use kade_protocol::api::client::InteractionKind;
use kade_protocol::terminal::{Input, MouseAction, MouseButton as TerminalButton};
use kade_terminal::TerminalLink;
use std::cell::Cell;
use std::rc::Rc;

const BUTTONS: [(MouseButton, TerminalButton); 3] = [
    (MouseButton::Left, TerminalButton::Left),
    (MouseButton::Middle, TerminalButton::Middle),
    (MouseButton::Right, TerminalButton::Right),
];

#[derive(Clone, Copy)]
pub(crate) struct Press {
    pub(super) pane: PaneId,
    bounds: Bounds<Pixels>,
}

pub(crate) struct LinkPress {
    pub(super) pane: PaneId,
    position: Point<Pixels>,
    target: TerminalLink,
}

pub(super) fn mouse_releases(mut root: Div, cx: &Context<Desktop>) -> Div {
    for (index, (button, terminal_button)) in BUTTONS.into_iter().enumerate() {
        let release = || {
            cx.listener(move |app, event: &MouseUpEvent, w, cx| {
                if button == MouseButton::Left
                    && let Some(press) = app.input.pointer.pending_link.take()
                {
                    app.release_link(press, event.position, cx);
                }

                if button == MouseButton::Left
                    && let Some((tab, preview)) = app.input.drag.window.take()
                    && preview.upgrade().is_some()
                    && cx.has_active_drag()
                    && !Bounds::new(Point::default(), w.viewport_size()).contains(&event.position)
                {
                    tab.open_window(app, cx);
                }

                if let Some(press) = app.input.pointer.presses[index].take()
                    && let Some(terminal) = app.workspace.screen(press.pane)
                {
                    let input = terminal.mouse_at(
                        MouseAction::Release(terminal_button),
                        event.position,
                        press.bounds,
                        event.modifiers,
                    );
                    app.workspace.send_pane_input(press.pane, input);
                }
            })
        };

        root = root
            .on_mouse_up(button, release())
            .on_mouse_up_out(button, release());
    }

    root
}

impl Desktop {
    fn release_link(&mut self, press: LinkPress, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.overlay.palette.is_some()
            || self.workspace.focused_pane() != Some(press.pane)
            || drag::moved_past_click(press.position, position)
        {
            return;
        }

        if let Some(bounds) = self
            .workspace
            .panes()
            .get(&press.pane)
            .and_then(|pane| pane.terminal_bounds.get())
            && bounds.contains(&position)
            && let Some(terminal) = self.workspace.screen_mut(press.pane)
            && terminal.accepts_pointer()
        {
            let (col, row) = terminal.cell_at(position, bounds);
            if terminal.link_at(col, row).as_ref() == Some(&press.target) {
                self.open_terminal_link(press.target, cx);
            }
        }
    }

    fn open_terminal_link(&mut self, link: TerminalLink, cx: &mut Context<Self>) {
        if !self.workspace.view().native_io() {
            return;
        }

        match link {
            TerminalLink::File(path) if self.workspace.host().is_remote() => {
                self.overlay.confirm_file_path(
                    &mut self.workspace,
                    &mut self.input,
                    Some(path),
                    FileEntry::Download,
                );
            }
            TerminalLink::File(path) => {
                self.preview_files(
                    self.workspace.focused_pane(),
                    PreviewRequest::Path(path.into()),
                    cx,
                );
            }
            TerminalLink::Web(url) => {
                if let Err(error) = self.workspace.open_browser_link(&url, cx) {
                    self.feedback.show(error.to_string(), cx);
                }
            }
        }

        cx.notify();
    }

    pub(crate) fn press_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.workspace.focused_display_pane() == Some(id) {
            self.workspace.send_pane_input(id, Input::Focus);
        } else {
            self.focus_id(id, cx);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct HitTarget {
    pub(crate) id: PaneId,
    pub(crate) draggable: bool,
    pub(crate) floating: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    Terminal,
    DragPane,
    MoveFloat,
}

impl HitTarget {
    fn gesture(self, button: MouseButton, modifiers: Modifiers) -> Gesture {
        if !modifiers.platform || modifiers.shift {
            return Gesture::Terminal;
        }

        // AppKit reports Control-click to GPUI as a secondary click.
        let control_click = (button == MouseButton::Left && modifiers.control)
            || (cfg!(target_os = "macos") && button == MouseButton::Right);
        if self.floating && control_click {
            return Gesture::MoveFloat;
        }

        if self.draggable && button == MouseButton::Left {
            return Gesture::DragPane;
        }

        Gesture::Terminal
    }
}

fn finish_selection(app: &mut Desktop, id: PaneId, cx: &mut Context<Desktop>) {
    if app.input.keyboard.copy_mode.is_none()
        && let Some(terminal) = app.workspace.screen_mut(id)
        && terminal.finish_pointer_selection()
    {
        let copied = if app.settings.config.workspace.copy_on_select {
            terminal.copy_selection()
        } else {
            Ok(None)
        };

        app.client_control
            .report_interaction(&app.workspace, id, InteractionKind::Selection);
        match copied {
            Ok(Some(text)) if !text.is_empty() => {
                app.client_control
                    .copy_terminal_text(&app.workspace, id, text, cx);
            }
            Err(error) => {
                app.feedback
                    .show(format!("Cannot copy selection. {error}"), cx);
            }
            _ => (),
        }
    }
}

pub(crate) fn mouse_events(
    mut view: Div,
    target: HitTarget,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    cx: &Context<Desktop>,
) -> Div {
    let id = target.id;

    for (index, (button, _)) in BUTTONS.into_iter().enumerate() {
        let press_bounds = Rc::clone(&bounds);
        view = view.on_mouse_down(
            button,
            cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                if button == MouseButton::Left {
                    app.input.pointer.pending_link = None;
                }

                let gesture = target.gesture(button, event.modifiers);
                if gesture == Gesture::MoveFloat {
                    app.start_floating_drag(id, None, event, w, cx);
                    return;
                }

                if let Some(bounds) = press_bounds.get()
                    && app
                        .workspace
                        .screen(id)
                        .is_some_and(Emulator::accepts_pointer)
                {
                    mouse_down(app, id, index, event, bounds, gesture, cx);
                    if cfg!(any(target_os = "ios", target_os = "android"))
                        && button == MouseButton::Left
                        && w.last_input_was_touch()
                        && w.insets().ime.bottom == Pixels::ZERO
                    {
                        w.request_virtual_keyboard();
                    }
                }
            }),
        );
    }

    let finish_selection =
        || cx.listener(move |app, _: &MouseUpEvent, _, cx| finish_selection(app, id, cx));

    let wheel_bounds = Rc::clone(&bounds);
    view.on_scroll(cx.listener(move |s, e: &ScrollEvent, _, cx| {
        if matches!(s.input.drag.pane, Some(PaneDrag::Scroll(_))) {
            cx.stop_propagation();
            return;
        }

        let application_scroll = s.workspace.focused_pane() == Some(id)
            && s.overlay.palette.is_none()
            && !e.modifiers.shift;
        let Some(bounds) = wheel_bounds.get() else {
            return;
        };

        let input_bounds = application_scroll.then_some(bounds);
        if let Some(terminal) = s.workspace.screen_mut(id) {
            match terminal.scroll_event(e, input_bounds) {
                Ok(Scroll::Input(input)) => {
                    s.workspace.send_pane_input(id, input);
                }
                Ok(Scroll::Repaint) => {
                    s.workspace.reveal_terminal_scrollbar(id, &s.grid);
                    cx.notify();
                }
                Ok(Scroll::Unchanged) => (),
                Err(_) => tracing::warn!(pane = %id, "Cannot scroll pane"),
            }
        }
    }))
    .on_mouse_up(MouseButton::Left, finish_selection())
    .on_mouse_up_out(MouseButton::Left, finish_selection())
    .on_mouse_move(cx.listener(move |app, event: &MouseMoveEvent, window, cx| {
        if let Some(bounds) = bounds.get()
            && app
                .workspace
                .screen(id)
                .is_some_and(Emulator::accepts_pointer)
        {
            mouse_move(app, id, event, bounds, window, cx);
        }
    }))
}

fn mouse_down(
    app: &mut Desktop,
    id: PaneId,
    index: usize,
    event: &MouseDownEvent,
    bounds: Bounds<Pixels>,
    gesture: Gesture,
    cx: &mut Context<Desktop>,
) {
    let (button, terminal_button) = BUTTONS[index];
    app.overlay
        .finish_sidebar_filter(&mut app.workspace, &mut app.input, cx);

    let inside = app.overlay.palette.is_none() && bounds.contains(&event.position);
    if inside {
        app.client_control
            .report_interaction(&app.workspace, id, InteractionKind::Click);
    }

    if app.panel.focused {
        app.panel.focused = false;
        cx.notify();
    }

    if app.input.keyboard.copy_mode.is_some() {
        app.input.exit_copy_mode(&mut app.workspace);
        cx.notify();
    }

    if button == MouseButton::Left
        && !event.modifiers.shift
        && (event.modifiers.control || event.modifiers.platform)
        && inside
        && let Some(link) = app.workspace.screen_mut(id).and_then(|terminal| {
            let (col, row) = terminal.cell_at(event.position, bounds);
            terminal.link_at(col, row)
        })
    {
        if gesture == Gesture::DragPane {
            if app.workspace.focused_display_pane() != Some(id) {
                app.focus_id(id, cx);
            }

            app.input.pointer.pending_link = Some(LinkPress {
                pane: id,
                position: event.position,
                target: link,
            });
            return;
        }

        app.focus_id(id, cx);
        app.open_terminal_link(link, cx);
        cx.stop_propagation();
        return;
    }

    if gesture == Gesture::DragPane {
        return;
    }

    let tracking = !event.modifiers.shift && inside && tracks_mouse(app, id);
    if tracking {
        if app.workspace.focused_display_pane() != Some(id) {
            app.focus_id(id, cx);
        }

        if let Some(input) = app.workspace.screen(id).map(|terminal| {
            terminal.mouse_at(
                MouseAction::Press(terminal_button),
                event.position,
                bounds,
                event.modifiers,
            )
        }) && app.workspace.send_pane_input(id, input)
        {
            app.input.pointer.presses[index] = Some(Press { pane: id, bounds });
        }

        cx.stop_propagation();
    } else if button == MouseButton::Left
        && let Some(terminal) = app.workspace.screen_mut(id)
    {
        let (col, row) = terminal.cell_at(event.position, bounds);
        match terminal.start_selection(col, row, event.click_count >= 2) {
            Ok(()) => cx.notify(),
            Err(error) => app
                .feedback
                .show(format!("Cannot start selection. {error}"), cx),
        }

        app.press_pane(id, cx);
        cx.stop_propagation();
    }
}

fn mouse_move(
    app: &mut Desktop,
    id: PaneId,
    event: &MouseMoveEvent,
    bounds: Bounds<Pixels>,
    window: &Window,
    cx: &mut Context<Desktop>,
) {
    if cx.has_active_drag() || app.input.drag.pane.is_some() {
        return;
    }

    let focused = app.workspace.focused_display_pane();
    if focused != Some(id) {
        if app.settings.config.workspace.focus_follows_mouse
            && window.is_window_active()
            && event.pressed_button.is_none()
            && bounds.contains(&event.position)
            && focused.is_some_and(|id| {
                app.accepts_composition(id) && app.input.composition(id).is_none()
            })
            && app.input.keyboard.pending_paste.is_none()
            && !app.input.keyboard.held_keys.has_owner()
            && app
                .workspace
                .panes()
                .get(&id)
                .is_some_and(|pane| !pane.status.is_closed())
        {
            app.focus_id(id, cx);
        }
        return;
    }

    let captured = event.pressed_button.and_then(|pressed| {
        BUTTONS
            .iter()
            .enumerate()
            .find_map(|(index, &(button, terminal))| {
                (button == pressed
                    && app.input.pointer.presses[index].is_some_and(|press| press.pane == id))
                .then_some((index, terminal))
            })
    });
    if let Some((index, _)) = captured {
        app.input.pointer.presses[index] = Some(Press { pane: id, bounds });
    }

    let hover = event.pressed_button.is_none()
        && !event.modifiers.shift
        && app.overlay.palette.is_none()
        && bounds.contains(&event.position);
    let has_screen = app
        .workspace
        .panes()
        .get(&id)
        .is_some_and(|pane| pane.status.has_screen());
    let Some(terminal) = app.workspace.screen_mut(id) else {
        return;
    };
    if captured.is_some() || hover {
        if !has_screen || !terminal.tracks_motion(captured.is_some()).unwrap_or(false) {
            return;
        }
        let input = terminal.mouse_at(
            MouseAction::Motion(captured.map(|(_, terminal)| terminal)),
            event.position,
            bounds,
            event.modifiers,
        );
        app.workspace.send_pane_input(id, input);
    } else if event.pressed_button == Some(MouseButton::Left)
        && captured.is_none()
        && app.input.keyboard.copy_mode.is_none()
    {
        let (col, row) = terminal.cell_at(event.position, bounds);
        match terminal.extend_selection(col, row) {
            Ok(true) => cx.notify(),
            Ok(false) => (),
            Err(error) => {
                terminal.finish_selection();
                app.feedback
                    .show(format!("Cannot extend selection. {error}"), cx);
            }
        }
    }
}

fn tracks_mouse(app: &mut Desktop, id: PaneId) -> bool {
    app.workspace
        .panes()
        .get(&id)
        .is_some_and(|pane| pane.status.has_screen())
        && app
            .workspace
            .screen_mut(id)
            .is_some_and(|screen| screen.mouse_tracking().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::{Gesture, HitTarget, Modifiers, MouseButton};

    #[test]
    fn repositioning_a_float_takes_precedence_over_a_tab_drag() {
        let floating = HitTarget {
            id: crate::test_pane(1),
            draggable: true,
            floating: true,
        };
        let tile = HitTarget {
            floating: false,
            ..floating
        };
        let platform = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        let control = Modifiers {
            control: true,
            ..platform
        };

        assert_eq!(
            floating.gesture(MouseButton::Left, platform),
            Gesture::DragPane
        );
        assert_eq!(
            floating.gesture(MouseButton::Left, control),
            Gesture::MoveFloat
        );
        assert_eq!(tile.gesture(MouseButton::Left, control), Gesture::DragPane);
        assert_eq!(tile.gesture(MouseButton::Right, control), Gesture::Terminal);
        assert_eq!(
            floating.gesture(MouseButton::Middle, control),
            Gesture::Terminal
        );

        let shifted = Modifiers {
            shift: true,
            ..control
        };
        assert_eq!(
            floating.gesture(MouseButton::Left, shifted),
            Gesture::Terminal
        );
        assert_eq!(tile.gesture(MouseButton::Left, shifted), Gesture::Terminal);

        let only_float = HitTarget {
            draggable: false,
            ..floating
        };
        assert_eq!(
            only_float.gesture(MouseButton::Left, platform),
            Gesture::Terminal
        );
        assert_eq!(
            only_float.gesture(MouseButton::Left, control),
            Gesture::MoveFloat
        );
        assert_eq!(
            only_float.gesture(MouseButton::Left, Modifiers::default()),
            Gesture::Terminal
        );

        let secondary = if cfg!(target_os = "macos") {
            Gesture::MoveFloat
        } else {
            Gesture::Terminal
        };
        assert_eq!(floating.gesture(MouseButton::Right, platform), secondary);
    }
}
