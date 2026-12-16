use super::Priority::{Resume, Scheduled, User};
use super::Service::{Metadata, Provider};
use super::{BlockKind, BlockOpenScheduler, GLOBAL, ROUND, USER_RESERVE, attempt};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError::Empty;

#[test]
fn a_full_host_cannot_block_another_host_or_its_own_catalog() {
    let mut queue = BlockOpenScheduler::default();
    let host = Arc::from("build");
    let slots = [(); 4].map(|()| {
        queue
            .enqueue(Arc::clone(&host), Provider(BlockKind::Terminal), User)
            .0
    });
    let (_, waiting) = queue.enqueue(Arc::clone(&host), Provider(BlockKind::Terminal), User);
    let (_, catalog) = queue.enqueue(host, Metadata, Resume);
    let (_, other) = queue.enqueue("db".into(), Provider(BlockKind::Terminal), Resume);
    assert_eq!(waiting.try_recv(), Err(Empty));
    assert_eq!(catalog.try_recv(), Ok(()));
    assert_eq!(other.try_recv(), Ok(()));
    queue.release(slots[0]);
    assert_eq!(waiting.try_recv(), Ok(()));
}

#[test]
fn reserve_capacity_for_input_and_never_exceed_the_global_limit() {
    let mut queue = BlockOpenScheduler::default();
    let slots = (0..GLOBAL)
        .map(|i| {
            queue.enqueue(
                i.to_string().into(),
                Provider(BlockKind::Terminal),
                Scheduled,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(queue.running.len(), GLOBAL - USER_RESERVE);
    for _ in 0..USER_RESERVE {
        let (_, active) = queue.enqueue("laptop".into(), Provider(BlockKind::Terminal), User);
        assert_eq!(active.try_recv(), Ok(()));
    }
    let (_, user) = queue.enqueue("server".into(), Metadata, User);
    assert_eq!(user.try_recv(), Err(Empty));
    assert_eq!(queue.running.len(), GLOBAL);
    queue.release(slots[0].0);
    assert_eq!(user.try_recv(), Ok(()));
    assert_eq!(queue.running.len(), GLOBAL);
    assert_eq!(slots.last().unwrap().1.try_recv(), Err(Empty));
}

#[test]
fn a_user_can_start_before_recovery_and_canceled_work_never_runs() {
    let mut queue = BlockOpenScheduler::default();
    let job = |queue: &mut BlockOpenScheduler, priority| {
        queue.enqueue("work".into(), Provider(BlockKind::Terminal), priority)
    };
    let slots = [(); 4].map(|()| job(&mut queue, User).0);
    let (_, scheduled) = job(&mut queue, Scheduled);
    let (cancel, canceled) = job(&mut queue, Resume);
    let (_, resume) = job(&mut queue, Resume);
    let (_, user) = job(&mut queue, User);
    queue.release(cancel);
    queue.release(slots[0]);
    assert_eq!(user.try_recv(), Ok(()));
    assert!(canceled.try_recv().is_err());
    queue.release(slots[1]);
    assert_eq!(resume.try_recv(), Ok(()));
    assert_eq!(scheduled.try_recv(), Err(Empty));
    queue.release(slots[2]);
    assert_eq!(scheduled.try_recv(), Ok(()));
}

#[test]
fn automatic_attempts_leave_room_for_one_user_per_service() {
    let mut queue = BlockOpenScheduler::default();
    for service in [
        Provider(BlockKind::Terminal),
        Provider(BlockKind::Filesystem),
        Metadata,
    ] {
        for _ in 1..service.limit() {
            let (_, granted) = queue.enqueue("host".into(), service, Resume);
            assert_eq!(granted.try_recv(), Ok(()));
        }
        let (_, pending) = queue.enqueue("host".into(), service, Scheduled);
        let (_, interactive) = queue.enqueue("host".into(), service, User);
        assert_eq!(pending.try_recv(), Err(Empty));
        assert_eq!(interactive.try_recv(), Ok(()));
    }
}

#[test]
fn repeated_resumes_cannot_starve_a_scheduled_attempt() {
    let mut queue = BlockOpenScheduler::default();
    let job =
        |queue: &mut BlockOpenScheduler, priority| queue.enqueue("work".into(), Metadata, priority);
    let mut running = job(&mut queue, Resume).0;
    let (_, scheduled) = job(&mut queue, Scheduled);
    for _ in 0..ROUND {
        let (id, resume) = job(&mut queue, Resume);
        queue.release(running);
        assert_eq!(resume.try_recv(), Ok(()));
        running = id;
    }
    let (_, last) = job(&mut queue, Resume);
    queue.release(running);
    assert_eq!(scheduled.try_recv(), Ok(()));
    assert_eq!(last.try_recv(), Err(Empty));
}

#[test]
fn failed_handshakes_release_capacity_before_returning() {
    let host = Arc::from("error");
    for _ in 0..GLOBAL {
        let result = attempt(
            &host,
            Metadata,
            Scheduled,
            || true,
            || Err::<(), _>("error"),
        );
        assert_eq!(result, Some(Err("error")));
    }
}

#[test]
fn previews_cannot_consume_terminal_or_control_slots() {
    let mut scheduler = BlockOpenScheduler::default();
    let host: Arc<str> = "work".into();
    let preview = Provider(BlockKind::Filesystem);
    let slots = [(); 2].map(|()| scheduler.enqueue(Arc::clone(&host), preview, User).0);
    let (_, waiting) = scheduler.enqueue(Arc::clone(&host), preview, User);
    assert_eq!(waiting.try_recv(), Err(Empty));
    for service in [Provider(BlockKind::Terminal), Metadata] {
        let (_, ready) = scheduler.enqueue(Arc::clone(&host), service, User);
        assert_eq!(ready.try_recv(), Ok(()));
    }
    scheduler.release(slots[1]);
    assert_eq!(waiting.try_recv(), Ok(()));
}

#[test]
fn previews_across_hosts_leave_room_for_interactive_connections() {
    let mut scheduler = BlockOpenScheduler::default();
    for id in 0..GLOBAL {
        scheduler.enqueue(id.to_string().into(), Provider(BlockKind::Filesystem), User);
    }
    assert_eq!(scheduler.running.len(), GLOBAL - USER_RESERVE);
    for service in [Provider(BlockKind::Terminal), Metadata] {
        let (_, ready) = scheduler.enqueue("local".into(), service, User);
        assert_eq!(ready.try_recv(), Ok(()));
    }
}
