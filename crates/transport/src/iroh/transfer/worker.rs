use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::task::{self, JoinError, JoinHandle};
use tokio_util::sync::CancellationToken;

/// A blocking file operation that checks whether the transfer still needs it.
#[must_use = "dropping the task requests cancellation"]
pub struct CopyTask<T> {
    worker: JoinHandle<T>,
    stop: CancellationToken,
}

impl<T> CopyTask<T> {
    /// Run a file operation with a cancellation check for its synchronous loops.
    pub fn spawn(work: impl FnOnce(&dyn Fn() -> bool) -> T + Send + 'static) -> Self
    where
        T: Send + 'static,
    {
        let stop = CancellationToken::new();
        let canceled = stop.clone();
        let worker = task::spawn_blocking(move || work(&|| canceled.is_cancelled()));
        Self { worker, stop }
    }

    /// Request cancellation without giving up the worker's result.
    pub fn cancel(&self) {
        self.stop.cancel();
    }
}

impl<T> Future for CopyTask<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.worker).poll(cx)
    }
}

impl<T> Drop for CopyTask<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::CopyTask;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn dropping_a_transfer_stops_a_running_reader() -> anyhow::Result<()> {
        let (start, started) = oneshot::channel();
        let (resume, wait) = oneshot::channel();
        let (done, stopped) = oneshot::channel();
        let reader = CopyTask::spawn(move |canceled| {
            start.send(canceled()).expect("report initial state");
            wait.blocking_recv().expect("resume reader");
            done.send(canceled()).expect("report final state");
        });
        assert!(!started.await?);
        drop(reader);
        resume.send(()).expect("reader still running");
        assert!(stopped.await?);
        Ok(())
    }

    #[tokio::test]
    async fn the_receiver_can_wait_for_cleanup_after_cancellation() -> anyhow::Result<()> {
        let (resume, wait) = oneshot::channel();
        let cleanup = CopyTask::spawn(move |canceled| {
            wait.blocking_recv().expect("resume cleanup");
            canceled()
        });
        cleanup.cancel();
        resume.send(()).expect("cleanup still running");
        assert!(cleanup.await?);
        Ok(())
    }
}
