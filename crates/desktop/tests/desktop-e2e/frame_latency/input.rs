//! Check the input sequence before attributing the visible result to it.

use super::trace::Span;

#[derive(Clone, Copy, Debug)]
pub(super) enum Trigger {
    Key,
    KeyThenText,
    HostReply,
    Press,
    Scroll,
    Select,
    Motion { sent: usize },
    DragAndRelease,
    Configure,
}

pub(super) struct Input {
    pub id: u64,
    pub span: Span,
    pub kind: String,
    pub invalidated: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Dispatch {
    /// Window configuration is a compositor request without an input ID.
    pub id: Option<u64>,
    pub cause: u64,
    pub combined_motion: usize,
}

impl Trigger {
    pub(super) const fn scope(self) -> &'static str {
        match self {
            Self::HostReply => "host response",
            Self::Configure => "compositor request",
            _ => "local input",
        }
    }

    pub(super) fn dispatch(
        self,
        sent: u64,
        inputs: &[Input],
        draws: &[Span],
    ) -> Result<Dispatch, &'static str> {
        let mut discrete = inputs.iter().filter(|input| {
            matches!(
                input.kind.as_str(),
                "key_down" | "key_up" | "mouse_down" | "mouse_up"
            )
        });
        let mut take = |kind| {
            discrete
                .next()
                .filter(|event| event.kind == kind)
                .ok_or("missing or out-of-order discrete input")
        };

        let mut combined_motion = 0;
        let event = match self {
            Self::Configure => None,
            Self::Key | Self::HostReply => Some(take("key_down")?),
            Self::KeyThenText => {
                take("key_down")?;
                take("key_up")?;
                Some(take("key_down")?)
            }
            Self::Press => Some(take("mouse_down")?),
            Self::Scroll => Some(
                inputs
                    .iter()
                    .find(|event| event.kind == "scroll")
                    .ok_or("missing scroll dispatch")?,
            ),
            Self::Select | Self::DragAndRelease => {
                let down = take("mouse_down")?;
                let moved = inputs
                    .iter()
                    .find(|event| event.kind == "mouse_move" && event.span.start > down.span.start)
                    .ok_or("missing motion after press")?;
                if matches!(self, Self::DragAndRelease)
                    && take("mouse_up")?.span.start <= moved.span.start
                {
                    return Err("release before motion");
                }
                Some(moved)
            }
            Self::Motion { sent } => {
                let moves: Vec<_> = inputs
                    .iter()
                    .filter(|event| event.kind == "mouse_move")
                    .collect();
                combined_motion = merged_moves(sent, &moves, draws)?;
                Some(*moves.last().ok_or("missing pointer motion")?)
            }
        };

        if matches!(self, Self::Key | Self::KeyThenText | Self::HostReply)
            && let Some(release) = discrete.next()
            && release.kind != "key_up"
        {
            return Err("expected final key release");
        }
        if discrete.next().is_some() {
            return Err("unexpected additional discrete input");
        }

        Ok(Dispatch {
            id: event.map(|input| input.id),
            cause: event.map_or(sent, |input| input.span.start),
            combined_motion,
        })
    }
}

fn merged_moves(sent: usize, moves: &[&Input], draws: &[Span]) -> Result<usize, &'static str> {
    let before_dispatch = sent
        .checked_sub(moves.len())
        .ok_or("more pointer motion than injected")?;
    // GPUI can handle several dispatches before drawing the latest position.
    let before_draw = moves
        .windows(2)
        .filter(|pair| {
            let index = draws.partition_point(|span| span.start < pair[0].span.start);
            draws
                .get(index)
                .is_none_or(|span| span.start >= pair[1].span.start)
        })
        .count();
    Ok(before_dispatch + before_draw)
}
