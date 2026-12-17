//! Terminal state and the conditions for completing an undo.

/// Why a terminal could not accept an input batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    /// The writer belongs to another connection generation.
    #[error("The terminal is reconnecting")]
    Connecting,
    /// No space remains in the input queue.
    #[error("The terminal input queue is full")]
    Full,
    /// The writer stopped.
    #[error("The terminal is disconnected")]
    Disconnected,
}

/// Last observed state of one terminal connection.
pub enum ScreenStatus {
    /// The layout knows the block, but the view has no terminal replica.
    Dormant,
    /// Waiting for the first screen.
    Connecting,
    /// The screen is available.
    Live,
    /// The screen is available but the input queue is full.
    Backpressure,
    /// The transport ended.
    Disconnected,
    /// The terminal ended with a reason.
    Closed(String),
}

impl ScreenStatus {
    /// A full input queue does not invalidate the displayed screen.
    #[must_use]
    pub const fn has_screen(&self) -> bool {
        matches!(self, Self::Live | Self::Backpressure)
    }

    /// Update the queue state without treating an early write as a first screen.
    pub fn sent(&mut self, result: Result<(), InputError>) -> bool {
        *self = match result {
            Ok(()) if matches!(self, Self::Backpressure) => Self::Live,
            Ok(()) => return true,
            Err(InputError::Connecting) => Self::Connecting,
            Err(InputError::Full) if self.has_screen() => Self::Backpressure,
            Err(InputError::Full) => return false,
            Err(InputError::Disconnected) => Self::Closed("Disconnected".into()),
        };
        result.is_ok()
    }

    /// Only a transport failure permits a manual retry.
    #[must_use]
    pub const fn can_retry(&self) -> bool {
        matches!(self, Self::Disconnected)
    }

    /// The current connection can no longer send input.
    #[must_use]
    pub const fn is_closed(&self) -> bool {
        matches!(self, Self::Disconnected | Self::Closed(_))
    }
}

/// Whether a restored tab is safe to display and accept queued input.
#[derive(Debug, PartialEq, Eq)]
pub enum Restore {
    /// Focus changed or a terminal is gone.
    Cancel,
    /// Await the catalog or an initial screen.
    Wait,
    /// All screens are ready.
    Show,
}

/// Check every screen. A closed terminal takes priority over a pending one.
pub(crate) fn restore<'a>(
    same_target: bool,
    catalog_ready: bool,
    screens: impl ExactSizeIterator<Item = Option<&'a ScreenStatus>>,
) -> Restore {
    if !same_target || screens.len() == 0 {
        return Restore::Cancel;
    }

    let mut waiting = !catalog_ready;
    for screen in screens {
        let Some(screen) = screen.filter(|status| !status.is_closed()) else {
            return Restore::Cancel;
        };
        waiting |= !screen.has_screen();
    }

    if waiting {
        Restore::Wait
    } else {
        Restore::Show
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::iter;

    #[test]
    fn early_input_and_backpressure_do_not_change_screen_readiness() {
        let mut status = ScreenStatus::Connecting;
        assert!(status.sent(Ok(())));
        assert!(!status.has_screen());
        assert!(!status.sent(Err(InputError::Full)));
        assert_eq!(
            restore(true, true, iter::once(Some(&status))),
            Restore::Wait
        );
        assert!(status.sent(Ok(())));
        assert!(matches!(status, ScreenStatus::Connecting));

        status = ScreenStatus::Live;
        assert!(!status.sent(Err(InputError::Full)));
        assert_eq!(
            restore(true, true, iter::once(Some(&status))),
            Restore::Show
        );
        assert!(status.sent(Ok(())));
        assert!(matches!(status, ScreenStatus::Live));
        assert!(!status.sent(Err(InputError::Connecting)));
        assert!(!status.has_screen());
        assert!(!status.sent(Err(InputError::Disconnected)));
        assert!(status.is_closed());
    }

    fn screen(label: &str) -> Option<ScreenStatus> {
        Some(match label {
            "connecting" => ScreenStatus::Connecting,
            "live" => ScreenStatus::Live,
            "busy" => ScreenStatus::Backpressure,
            "disconnected" => ScreenStatus::Disconnected,
            "closed" => ScreenStatus::Closed(String::new()),
            "missing" => return None,
            _ => panic!("unknown screen state {label}"),
        })
    }

    #[test]
    fn lean_undo_screens() {
        for trace in include_str!("../../tests/fixtures/undo-screens.tsv").lines() {
            let [target, catalog, a, b, result] =
                trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let screens = [screen(a), screen(b)];

            let actual = restore(
                target.parse().unwrap(),
                catalog.parse().unwrap(),
                screens.iter().map(Option::as_ref),
            );

            let expected = match result {
                "cancel" => Restore::Cancel,
                "wait" => Restore::Wait,
                "show" => Restore::Show,
                _ => panic!("unknown decision {result}"),
            };
            assert_eq!(actual, expected, "{trace}");
        }
    }
}
