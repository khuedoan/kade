//! Preserve submission order across independent streams. Only a change of stream needs a fence.

use crate::terminal::InputError;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Default)]
struct Queue {
    pending: Mutex<VecDeque<Arc<()>>>,
    changed: Condvar,
}

/// A worker can wait on a position without keeping the command in the queue.
#[derive(Clone)]
pub(crate) struct Position {
    queue: Arc<Queue>,
    id: Arc<()>,
}

impl Position {
    pub(crate) fn wait(&self) -> bool {
        let mut pending = self.queue.pending.lock().expect("input order");
        loop {
            match pending.iter().position(|item| Arc::ptr_eq(item, &self.id)) {
                None => return false,
                Some(0) => return true,
                Some(_) => pending = self.queue.changed.wait(pending).expect("input order"),
            }
        }
    }
}

/// One command or a run of inputs on the same ordered transport.
pub struct Turn(pub(crate) Position);

impl Turn {
    /// Wait on a worker, never on the thread that submits commands.
    ///
    /// # Panics
    /// Panics if a worker poisoned the ordering lock.
    pub fn wait(&self) {
        assert!(self.0.wait(), "a live turn owns its position");
    }

    /// Coalescing across another stream would change observable order.
    ///
    /// # Panics
    /// Panics if a worker poisoned the ordering lock.
    #[must_use]
    pub fn last(&self) -> bool {
        self.0
            .queue
            .pending
            .lock()
            .expect("input order")
            .back()
            .is_some_and(|tail| Arc::ptr_eq(tail, &self.0.id))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let Position { queue, id } = &self.0;
        let mut pending = queue.pending.lock().expect("input order");
        if let Some(index) = pending.iter().position(|item| Arc::ptr_eq(item, id)) {
            pending.remove(index);
            drop(pending);
            queue.changed.notify_all();
        }
    }
}

struct Batch {
    stream: Arc<()>,
    turn: Arc<Turn>,
    fence: Box<dyn Fn(Arc<Turn>) -> Result<(), InputError> + Send>,
}

/// A viewer's ordered input and workspace changes. Other hosts progress independently.
#[derive(Default)]
pub struct Order {
    queue: Arc<Queue>,
    batch: Mutex<Option<Batch>>,
}

impl Order {
    fn next(&self, batch: &mut Option<Batch>) -> Result<Turn, InputError> {
        if let Some(previous) = batch {
            (previous.fence)(Arc::clone(&previous.turn))?;
            *batch = None;
        }
        let id = Arc::new(());
        self.queue
            .pending
            .lock()
            .expect("input order")
            .push_back(Arc::clone(&id));
        Ok(Turn(Position {
            queue: Arc::clone(&self.queue),
            id,
        }))
    }

    /// Reserve a position before spawning the command worker.
    ///
    /// # Errors
    /// Return backpressure if the preceding writer cannot accept the fence.
    ///
    /// # Panics
    /// Panics if a worker poisoned the ordering lock.
    pub fn command(&self) -> Result<Turn, InputError> {
        self.next(&mut self.batch.lock().expect("input batch"))
    }

    /// Share a turn until the next command or a change of pane. The fence holds
    /// its copy until the host confirms admission or the attachment closes.
    ///
    /// # Errors
    /// Return backpressure if the preceding writer cannot accept the fence.
    ///
    /// # Panics
    /// Panics if a worker poisoned the ordering lock.
    pub fn input(
        &self,
        stream: &Arc<()>,
        fence: impl Fn(Arc<Turn>) -> Result<(), InputError> + Send + 'static,
    ) -> Result<Arc<Turn>, InputError> {
        let mut batch = self.batch.lock().expect("input batch");
        if let Some(previous) = &*batch
            && Arc::ptr_eq(&previous.stream, stream)
        {
            return Ok(Arc::clone(&previous.turn));
        }
        let turn = Arc::new(self.next(&mut batch)?);
        *batch = Some(Batch {
            stream: Arc::clone(stream),
            turn: Arc::clone(&turn),
            fence: Box::new(fence),
        });
        drop(batch);
        Ok(turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;

    #[test]
    fn only_switches_wait_for_admission_and_canceling_a_middle_turn_preserves_order() {
        let order = Order::default();
        let stream = Arc::new(());
        let (tx, rx) = mpsc::channel();
        let first = order
            .input(&stream, move |turn| {
                tx.send(turn).unwrap();
                Ok(())
            })
            .unwrap_or_else(|_| panic!("unexpected backpressure"));
        let second = order
            .input(&stream, |_| panic!("redundant fence"))
            .unwrap_or_else(|_| panic!("unexpected backpressure"));
        assert!(Arc::ptr_eq(&first, &second));
        drop((first, second));
        assert!(rx.try_recv().is_err());
        let split = order
            .command()
            .unwrap_or_else(|_| panic!("unexpected backpressure"));
        let receipt = rx.try_recv().unwrap();
        let canceled = order
            .command()
            .unwrap_or_else(|_| panic!("unexpected backpressure"));
        let focus = order
            .input(&Arc::new(()), |_| Ok(()))
            .unwrap_or_else(|_| panic!("unexpected backpressure"));
        drop(canceled);
        assert!(!split.last());
        let (sent, delivered) = mpsc::channel();
        thread::scope(|scope| {
            let first_sender = sent.clone();
            scope.spawn(move || {
                split.wait();
                first_sender.send("split").unwrap();
                drop(split);
            });
            scope.spawn(|| {
                focus.wait();
                sent.send("focus").unwrap();
            });
            assert_eq!(delivered.try_recv(), Err(mpsc::TryRecvError::Empty));
            drop(receipt);
            assert_eq!(delivered.recv().unwrap(), "split");
            assert_eq!(delivered.recv().unwrap(), "focus");
        });
    }
}
