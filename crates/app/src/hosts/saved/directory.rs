use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _};
use kade_client::Result;
use kade_client::connection::hosts::{self, HostKey, SavedHost};

struct Read {
    forget: Option<HostKey>,
    reply: Sender<Result<Vec<SavedHost>>>,
}

pub(in crate::hosts) struct Directory {
    reads: Sender<Read>,
}

impl Directory {
    pub(in crate::hosts) fn new(cx: &App) -> Self {
        let (directory, work) = Self::worker(|forget| {
            forget.map_or(Ok(()), hosts::forget)?;
            hosts::list()
        });
        let reads = directory.reads.clone();
        let mut worker = Some(cx.background_spawn(work));
        cx.on_app_quit(move |_| {
            reads.close();
            let worker = worker.take();
            async move {
                if let Some(worker) = worker {
                    worker.await;
                }
            }
        })
        .detach();
        directory
    }

    fn worker(
        mut read: impl FnMut(Option<&HostKey>) -> Result<Vec<SavedHost>>,
    ) -> (Self, impl Future<Output = ()>) {
        let (reads, pending) = async_channel::unbounded::<Read>();
        let work = async move {
            while let Ok(Read { forget, reply }) = pending.recv().await {
                if forget.is_some() || !reply.is_closed() {
                    drop(reply.try_send(read(forget.as_ref())));
                }
            }
        };
        (Self { reads }, work)
    }

    pub(in crate::hosts) fn read(
        &self,
        forget: Option<HostKey>,
    ) -> Receiver<Result<Vec<SavedHost>>> {
        let (reply, result) = async_channel::bounded(1);
        drop(self.reads.try_send(Read { forget, reply }));
        result
    }
}

#[test]
fn reopening_the_picker_after_canceling_the_reply_waits_for_forget() {
    use crate::hosts::preferences::test_host;
    use std::pin::pin;
    use std::task::{Context, Waker};

    let spare = test_host(0, "Spare");
    let studio = test_host(1, "Studio");
    let mut saved = vec![spare.clone(), studio.clone()];
    let (directory, work) = Directory::worker(move |forget| {
        if let Some(key) = forget {
            saved.retain(|host| &host.key != key);
        }
        Ok(saved.clone())
    });

    drop(directory.read(Some(spare.key)));
    let reopened = directory.read(None);
    directory.reads.close();
    assert!(
        pin!(work)
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_ready()
    );
    assert!(reopened.try_recv().unwrap().unwrap() == [studio]);
}
