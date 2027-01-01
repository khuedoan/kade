//! A slow disk must not queue every intermediate name reported by a host.

use gpui::App;
use kade_client::connection::{PeerId, hosts};
use std::collections::BTreeMap;
use std::mem;
use std::sync::{Arc, Mutex};

type Batch = BTreeMap<PeerId, String>;

pub(super) struct Names {
    pending: Arc<Mutex<Batch>>,
    changed: async_channel::Sender<()>,
}

impl Names {
    fn writer(mut save: impl FnMut(&PeerId, &str)) -> (Self, impl Future<Output = ()>) {
        let (changed, wakeups) = async_channel::bounded(1);
        let names = Self {
            pending: Arc::default(),
            changed,
        };

        let pending = Arc::clone(&names.pending);
        let write = async move {
            while wakeups.recv().await.is_ok() {
                let batch = mem::take(&mut *pending.lock().expect("pending host names"));

                for (id, name) in batch {
                    save(&id, &name);
                }
            }
        };

        (names, write)
    }

    pub(super) fn new(cx: &App) -> Self {
        use gpui::AppContext as _;

        let (names, write) = Self::writer(|id, name| {
            if hosts::update_name(id, name).is_err() {
                tracing::warn!("Cannot save host name");
            }
        });

        let mut writer = Some(cx.background_spawn(write));
        let stop = names.changed.clone();
        cx.on_app_quit(move |_| {
            stop.close();
            let writer = writer.take();
            async move {
                if let Some(writer) = writer {
                    writer.await;
                }
            }
        })
        .detach();

        names
    }

    pub(super) fn update(&self, id: PeerId, name: String) {
        let mut pending = self.pending.lock().expect("pending host names");

        if pending.is_empty() && self.changed.try_send(()).is_err() {
            return;
        }

        pending.insert(id, name);
    }
}

#[test]
fn only_the_latest_name_for_each_host_is_written_on_shutdown() {
    use std::pin::pin;
    use std::task::{Context, Waker};

    use crate::hosts::preferences::test_host;
    let desktop = test_host(0, "Office").key.id().clone();
    let laptop = test_host(1, "Travel").key.id().clone();
    let mut saved = Vec::new();
    {
        let (names, writer) = Names::writer(|id, name| saved.push((id.clone(), name.to_owned())));
        let mut writer = pin!(writer);
        let mut cx = Context::from_waker(Waker::noop());

        names.update(desktop.clone(), "Office".into());
        assert!(
            writer.as_mut().poll(&mut cx).is_pending(),
            "wait for more changes"
        );

        names.update(desktop.clone(), "Home".into());
        for n in 0..10_000 {
            names.update(laptop.clone(), format!("Travel {n}"));
        }

        names.changed.close();
        assert!(
            writer.poll(&mut cx).is_ready(),
            "flush the final batch and finish"
        );
    }

    assert_eq!(
        saved,
        [
            (desktop.clone(), "Office".into()),
            (desktop, "Home".into()),
            (laptop, "Travel 9999".into())
        ]
    );
}
