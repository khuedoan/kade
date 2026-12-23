use super::{Input, Loaded, Source, adjusted_size, command_from_id, metrics_at_size, validate};
use crate::actions::{Command, ScrollAction};
use crate::theme::CursorStyle;
use anyhow::Result;
use kade_config::Config;
use kade_config::commands::Builtin;

#[test]
fn font_commands_scale_custom_cells_and_reset_to_configuration() -> Result<()> {
    let config = Config::parse(
        "return {terminal={font_size=10,cell_width=6,line_height=15,cursor_style='block'}}",
    )?;
    let adjust = |current, step| metrics_at_size(&config.terminal, adjusted_size(current, step));

    let larger = adjust(19., 1);
    assert_eq!(
        (larger.font_size, larger.cell_width, larger.line_height),
        (20., 12., 30.)
    );
    assert_eq!(larger.cursor_style, CursorStyle::Block);

    assert_eq!(adjust(40., 1).font_size, 40.);
    assert_eq!(adjust(8., -1).font_size, 8.);
    assert_eq!(adjust(20., 0).font_size, 10.);
    assert_eq!(adjust(20., i32::MAX).font_size, 40.);

    Ok(())
}

#[test]
#[cfg(target_os = "macos")]
fn default_menlo_keeps_the_twelve_point_grid_and_zoom_steps() -> Result<()> {
    let config = Config::default();
    let base = metrics_at_size(&config.terminal, None);
    assert_eq!(
        (base.font_size, base.cell_width, base.line_height),
        (11.75, 7., 14.)
    );

    assert_eq!(adjusted_size(base.font_size, 1), Some(13));
    assert_eq!(adjusted_size(base.font_size, -1), Some(11));

    let reset = metrics_at_size(&config.terminal, adjusted_size(13., 0));
    assert_eq!(reset.font_size, base.font_size);

    for option in ["font_size=12", "font_family='Menlo'"] {
        let explicit = Config::parse(&format!("return {{terminal={{{option}}}}}"))?;
        assert_eq!(metrics_at_size(&explicit.terminal, None).font_size, 12.);
    }

    Ok(())
}

#[test]
fn zoom_and_configured_font_sizes_produce_the_same_grid() {
    let config = Config::default();

    for size in 8..=40 {
        let configured = kade_config::Terminal {
            font_size: Some(size),
            ..Default::default()
        };
        let direct = metrics_at_size(&configured, None);
        let zoomed = metrics_at_size(&config.terminal, Some(size));
        assert_eq!(direct.cell_width, zoomed.cell_width);
        assert_eq!(direct.line_height, zoomed.line_height);
    }
}

#[test]
fn shortcuts_accept_signed_scroll_distances() {
    use kade_terminal::ScrollbackAmount;

    for (name, expected) in [
        ("terminal.scroll -3 lines", ScrollbackAmount::Lines(-3)),
        (
            "terminal.scroll 0.25 pages",
            ScrollbackAmount::PageFraction(0.25),
        ),
    ] {
        assert!(
            matches!(command_from_id(name), Some(Command::Scroll(ScrollAction::By(amount))) if amount == expected)
        );
    }

    for name in [
        "terminal.scroll 0 lines",
        "terminal.scroll 0.5 lines",
        "terminal.scroll NaN pages",
        "terminal.scroll 2 pages",
    ] {
        assert!(command_from_id(name).is_none());
    }
}

#[test]
fn cli_and_desktop_resolve_the_same_commands() {
    for &action in Builtin::ALL {
        assert_eq!(Builtin::parse(action.invocation()), Some(action));
        assert!(command_from_id(action.invocation()).is_some(), "{action:?}");
    }
}

#[test]
fn failed_reload_preserves_actions() {
    let mut settings = Loaded::default();
    settings.replace(validate(Ok(Input {
        lua: Source::Lua("return {actions={test=function() end}}".into()),
        ..Input::default()
    })));

    for invalid in [
        "return {",
        "return {shortcuts={bindings={x='missing'}}}",
        "while true do end",
    ] {
        settings.replace(validate(Ok(Input {
            lua: Source::Lua(invalid.into()),
            ..Input::default()
        })));
        assert!(settings.error.is_some());
        assert!(
            settings
                .valid
                .for_view()
                .unwrap()
                .0
                .actions()
                .any(|name| name == "test")
        );
    }

    settings.replace(validate(Ok(Input::default())));
    assert!(settings.error.is_none());
    assert!(
        settings
            .valid
            .for_view()
            .unwrap()
            .0
            .actions()
            .next()
            .is_none()
    );
}

#[test]
fn actions_preserve_the_type_and_identity_of_their_target() {
    use kade_config::commands::Direction;
    let id = "00000000000000000000000000000001";
    assert!(
        matches!(command_from_id(&format!("window.select {id}")),Some(Command::OpenTab(target)) if target.to_string() == id)
    );
    assert!(
        matches!(command_from_id(&format!("session.select {id}")),Some(Command::BrowseSession(target)) if target.to_string() == id)
    );
    assert!(
        matches!(command_from_id(&format!("block.close {id}")),Some(Command::CloseBlock(target)) if target.to_string() == id)
    );
    assert!(
        matches!(command_from_id("pane.resize right 60"),Some(Command::ResizePane(Direction::Right,ratio)) if ratio.get()==60)
    );
}
