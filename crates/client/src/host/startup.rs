//! A local client can start one missing listener. Other failures end the attempt.

use std::time::{Duration, Instant};
use std::{io, thread};

fn missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

pub(super) fn connect<T>(
    mut open: impl FnMut() -> io::Result<T>,
    start: impl FnOnce() -> io::Result<()>,
    timeout: Duration,
) -> io::Result<T> {
    match open() {
        Err(error) if missing(&error) => start()?,
        result => return result,
    }
    let deadline = Instant::now() + timeout;
    let mut delay = Duration::from_millis(1);
    loop {
        match open() {
            Err(error) if missing(&error) => (),
            result => return result,
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The local Kade server did not start",
            ));
        };
        thread::sleep(delay.min(left));
        delay = (delay * 2).min(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn start_only_for_an_absent_or_stale_listener() -> io::Result<()> {
        for missing in [ErrorKind::NotFound, ErrorKind::ConnectionRefused] {
            let mut attempts = [Err(missing.into()), Err(missing.into()), Ok(7)].into_iter();
            let mut started = false;
            let value = connect(
                || attempts.next().unwrap(),
                || {
                    started = true;
                    Ok(())
                },
                Duration::from_secs(1),
            )?;
            assert_eq!(value, 7);
            assert!(started);
        }
        assert_eq!(
            connect(|| Ok(2), || panic!("already running"), Duration::ZERO)?,
            2
        );
        let denied = connect(
            || Err::<(), _>(ErrorKind::PermissionDenied.into()),
            || panic!("permission denied"),
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(denied.kind(), ErrorKind::PermissionDenied);
        Ok(())
    }

    #[test]
    fn stop_on_a_permanent_error_or_at_the_deadline() {
        for (next, expected) in [
            (ErrorKind::PermissionDenied, ErrorKind::PermissionDenied),
            (ErrorKind::NotFound, ErrorKind::TimedOut),
        ] {
            let mut errors = [ErrorKind::NotFound, next].into_iter();
            let failure = connect(
                || Err::<(), _>(errors.next().unwrap().into()),
                || Ok(()),
                Duration::ZERO,
            )
            .unwrap_err();
            assert_eq!(failure.kind(), expected);
        }
    }
}
