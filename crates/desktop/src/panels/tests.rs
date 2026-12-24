use super::{Desktop, PaneTarget, ProcessRef, Target};
use crate::scene;
use crate::session::{self, Event, TEST_BOOT};
use gpui::{Context, TestAppContext, px, size};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use serde_json::json;

#[gpui::test]
fn a_panel_cannot_select_a_replacement_job_by_name(cx: &mut TestAppContext) {
    cx.update(|cx| {
        scene::prepare(cx);
        scene::configure(r#"
            return {
                panels = {
                    Jobs = {
                        render = function(ctx)
                            for _, pane in ipairs(ctx.panes) do
                                if pane.pane ~= "main" then
                                    return {{ type = "button", text = pane.label, focus = pane.key }}
                                end
                            end
                            return {}
                        end,
                    },
                },
            }
        "#, cx).unwrap();
    });
    let root = cx.open_window(size(px(1100.), px(720.)), scene::new);
    cx.update(|cx| {
        let app = root.read(cx).unwrap().active(cx);
        app.update(cx, |app, cx| {
            let refresh = |app: &mut Desktop,
                           cx: &mut Context<Desktop>,
                           revision,
                           name: &str,
                           process: &str| {
                let mut catalog = session::catalog(
                    TEST_BOOT,
                    revision,
                    &json!([{"name":"main"}, {"name":"job"}]),
                );
                catalog["terminals"][1]["name"] = json!(name);
                catalog["terminals"][1]["process_id"] =
                    json!(session::scene_process(process).process);
                app.update_event(
                    Event::Catalog(WorkspaceSnapshot {
                        catalog: serde_json::from_value(catalog).unwrap(),
                        windows: Vec::new(),
                    }),
                    cx,
                );
                app.update_panel("Jobs".into(), cx);
            };
            app.panel.toggle_panel(&app.machines, "Jobs".into(), cx);
            refresh(app, cx, 1, "job", "job");
            let first = app.panel.selected_target();
            assert!(matches!(first, Some(Target::Focus(_))));
            refresh(app, cx, 2, "renamed", "job");
            assert_eq!(app.panel.selected_target(), first);
            refresh(app, cx, 3, "renamed", "replacement");
            assert_eq!(app.panel.selected_target(), None);
        });
    });
}

#[gpui::test]
fn a_click_before_the_next_panel_render_cannot_focus_a_replacement(cx: &mut TestAppContext) {
    cx.update(scene::prepare);
    let root = cx.open_window(size(px(1100.), px(720.)), scene::new);
    cx.update(|cx| {
        let app = root.read(cx).unwrap().active(cx);
        app.update(cx, |app, cx| {
            let id = app.workspace.layout().focused().unwrap();
            let original = session::scene_process("main");
            assert_eq!(app.workspace.panes()[&id].process, Some(original));
            let snapshot = app.panel_snapshot("Jobs".into(), cx);
            let key = snapshot.panes[0].0.key.clone();
            app.panel.snapshot = Some(snapshot);
            assert!(matches!(app.panel_focus_target(&key, cx), Some(PaneTarget::Attached(selected)) if selected == id));

            app.terminal_disconnected(id, Some(ProcessRef {
                process: session::scene_process("replacement").process,
                ..original
            }), cx);
            assert!(app.panel_focus_target(&key, cx).is_none());
        });
    });
}
