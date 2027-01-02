use super::content;
use crate::components::preview::FilePreview;
use crate::workspace::grid::Frame;
use gpui::RenderImage;
use image::metadata::LoopCount;
use std::cell::Cell;
use std::num::NonZeroU32;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Animation {
    image: Arc<RenderImage>,
    playback: Cell<Playback>,
}

#[derive(Clone, Copy)]
struct Playback {
    current: usize,
    remaining: LoopCount,
    next: Option<(usize, u64)>,
}

impl Animation {
    pub(super) fn new(animation: kade_preview::Animation) -> Self {
        let (frames, loops) = animation.into_parts();
        let frames = frames.into_iter().map(content::render_frame);
        Self {
            image: Arc::new(RenderImage::from_frames(frames)),
            playback: Cell::new(Playback {
                current: 0,
                remaining: loops,
                next: None,
            }),
        }
    }

    pub(super) fn frame(&self, frame: usize) -> FilePreview {
        FilePreview::Image {
            image: Arc::clone(&self.image),
            frame,
        }
    }

    pub(super) fn present(&self, frame: &mut Frame) -> FilePreview {
        let mut playback = self.playback.get();
        if let Some((index, deadline)) = playback.next {
            if frame.now_ms() < deadline {
                frame.wake_at(deadline);
                return self.frame(playback.current);
            }
            playback.current = index;
        }

        let index = playback.current;
        playback.next =
            next_frame(index, self.image.frame_count(), &mut playback.remaining).map(|next| {
                let duration = self.image.frame_duration(index);
                let delay = u64::try_from(duration.as_nanos().div_ceil(1_000_000))
                    .unwrap_or(u64::MAX)
                    .max(16);
                let deadline = frame.now_ms().saturating_add(delay);
                frame.wake_at(deadline);
                (next, deadline)
            });
        self.playback.set(playback);
        self.frame(index)
    }
}

fn next_frame(index: usize, frames: usize, remaining: &mut LoopCount) -> Option<usize> {
    if index + 1 < frames {
        return Some(index + 1);
    }

    if let LoopCount::Finite(count) = remaining {
        *count = NonZeroU32::new(count.get() - 1)?;
    }

    Some(0)
}

#[test]
fn lean_animation_frames() {
    use std::array;

    let cases = include_str!("../../../tests/fixtures/playback.tsv");
    assert_eq!(cases.lines().count(), 24);

    for case in cases.lines() {
        let mut fields = case.split('\t');
        let [frames, index, loops, expected] = array::from_fn(|_| fields.next().unwrap());
        assert!(fields.next().is_none());

        let mut remaining =
            NonZeroU32::new(loops.parse().unwrap()).map_or(LoopCount::Infinite, LoopCount::Finite);
        let result = next_frame(
            index.parse().unwrap(),
            frames.parse().unwrap(),
            &mut remaining,
        );

        let left = match remaining {
            LoopCount::Infinite => 0,
            LoopCount::Finite(count) => count.get(),
        };
        let actual = result.map_or_else(|| "stop".into(), |next| format!("{next} {left}"));
        assert_eq!(actual, expected, "{case}");
    }
}
