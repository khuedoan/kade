mod placement;
pub(crate) use self::placement::Placement;
pub(crate) mod titlebar;
use gpui::prelude::*;
use gpui::{App, AppContext, FocusHandle, Task, WeakEntity, Window, WindowHandle, WindowOptions};
pub(crate) const APP_ID: &str = "dev.kade";
const SIDEBAR_BUTTON_INSET: f32 = 42.;
pub(crate) fn reply_once<T>(channel: &async_channel::Sender<T>, value: T) {
    assert!(
        !matches!(
            channel.try_send(value),
            Err(async_channel::TrySendError::Full(_))
        ),
        "a desktop request can have only one reply"
    );
}

pub(crate) fn update_if_alive<T: 'static>(
    target: &WeakEntity<T>,
    cx: &mut impl AppContext,
    update: impl FnOnce(&mut T, &mut Context<T>),
) {
    if let Some(entity) = target.upgrade() {
        entity.update(cx, update);
    }
}

pub(crate) fn with_progress<V: 'static, P: Send + 'static, T: Send + 'static>(
    cx: &Context<V>,
    run: impl FnOnce(&async_channel::Sender<P>) -> T + Send + 'static,
    progress: impl Fn(&mut V, P) + 'static,
    finish: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> Task<()> {
    let (sender, updates) = async_channel::bounded(1);
    let worker = cx.background_spawn(async move { run(&sender) });

    cx.spawn(async move |view, cx| {
        while let Ok(value) = updates.recv().await {
            let Some(view) = view.upgrade() else { return };

            view.update(cx, |app, cx| {
                progress(app, value);
                cx.notify();
            });
        }

        let result = worker.await;
        update_if_alive(&view, cx, |app, cx| finish(app, result, cx));
    })
}
