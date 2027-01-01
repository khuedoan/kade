//! Record foreground work, optional scene markers and presentation times.

mod marker;
#[cfg(target_os = "macos")]
mod metal;
#[path = "ui_trace/scene.rs"]
mod scene;

pub(crate) use self::marker::overlay;

use crate::ui_trace::{Event, TRACE_PATH, monotonic_nanos};
use anyhow::Result;
use gpui::App;
use gpui::profiler::journal::{
    ForegroundEvent, ForegroundJournalCollector, ForegroundJournalEntry, IntervalBoundary,
};
#[cfg(target_os = "linux")]
use gpui_platform_linux::presentation;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use std::{env, thread};

pub(crate) struct Recorder {
    file: File,
    #[cfg(target_os = "macos")]
    metal: metal::Metal,
    #[cfg(target_os = "linux")]
    frames: Receiver<presentation::Event>,
}

pub(crate) fn open() -> Result<Option<Recorder>> {
    use anyhow::Context as _;

    let Some(path) = env::var_os(TRACE_PATH) else {
        return Ok(None);
    };

    Ok(Some(Recorder {
        file: File::create(path).context("Cannot create UI trace")?,
        #[cfg(target_os = "macos")]
        metal: metal::Metal::open()?,
        #[cfg(target_os = "linux")]
        frames: presentation::subscribe().context("Frame recorder already active")?,
    }))
}

pub(crate) fn record(cx: &mut App, recorder: Recorder) -> Result<()> {
    let markers = marker::install(cx);
    let journal = cx.foreground_journal().collector();
    thread::Builder::new()
        .name("kade-ui-trace".into())
        .spawn(move || {
            if export(journal, recorder, markers.as_ref()).is_err() {
                tracing::warn!("Kade UI trace failed");
            }
        })?;

    Ok(())
}

fn clock_sample() -> Result<(Instant, u64)> {
    for _ in 0..8 {
        let before = Instant::now();
        let nanos = monotonic_nanos()?;
        let uncertainty = before.elapsed();
        if uncertainty <= Duration::from_micros(100) {
            return Ok((before + uncertainty / 2, nanos));
        }
    }

    anyhow::bail!("Cannot correlate input and rendering clocks within 100 µs")
}

fn export(
    mut journal: ForegroundJournalCollector,
    recorder: Recorder,
    markers: Option<&Receiver<marker::Paint>>,
) -> Result<()> {
    let (anchor, anchor_nanos) = clock_sample()?;
    let duration_ns = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
    let nanos = |time: Instant| {
        time.checked_duration_since(anchor).map_or_else(
            || anchor_nanos.saturating_sub(duration_ns(anchor.duration_since(time))),
            |delta| anchor_nanos.saturating_add(duration_ns(delta)),
        )
    };

    let mut writer = BufWriter::new(recorder.file);
    let mut inputs = 0_u64;

    loop {
        let through = monotonic_nanos()?;
        let drained = journal.collect_unseen();
        if drained.lost != 0 {
            write_event(
                &mut writer,
                &Event::Lost {
                    count: drained.lost,
                },
            )?;
        }

        for entry in drained.entries {
            let event = match entry {
                ForegroundJournalEntry::Event(ForegroundEvent::Input(input)) => {
                    inputs += 1;
                    Event::Input {
                        id: inputs,
                        start: nanos(input.start),
                        end: nanos(input.end),
                        kind: input.kind.into(),
                        invalidated: input.caused_invalidation,
                    }
                }
                ForegroundJournalEntry::Boundary(IntervalBoundary::Presented(frame)) => {
                    Event::Frame {
                        dirty: frame.frame.dirty_at.map(nanos),
                        draw_start: nanos(frame.frame.draw_start),
                        draw_end: nanos(frame.frame.draw_end),
                        submit_start: nanos(frame.presentation.present_start),
                        submit_end: nanos(frame.presentation.present_end),
                    }
                }
                ForegroundJournalEntry::Event(ForegroundEvent::Draw(draw)) => Event::Draw {
                    start: nanos(draw.draw_start),
                    end: nanos(draw.draw_end),
                },
                _ => continue,
            };

            write_event(&mut writer, &event)?;
        }

        if let Some(events) = markers {
            for paint in events.try_iter() {
                write_event(
                    &mut writer,
                    &Event::Scene {
                        id: paint.id,
                        at: nanos(paint.at),
                    },
                )?;
            }
        }

        #[cfg(target_os = "macos")]
        for feedback in recorder.metal.drain(nanos) {
            write_event(&mut writer, &Event::Metal(feedback))?;
        }

        #[cfg(target_os = "linux")]
        for frame in recorder.frames.try_iter() {
            use presentation::Event as Feedback;

            let event = match frame {
                Feedback::Clock(id) => Event::Clock { id },
                Feedback::Submitted { start, end } => Event::Submitted {
                    start: nanos(start),
                    end: nanos(end),
                },
                Feedback::Presented {
                    start,
                    at,
                    refresh,
                    sequence,
                    flags,
                } => Event::Presented {
                    start: nanos(start),
                    at: u64::try_from(at.as_nanos())?,
                    refresh,
                    sequence,
                    flags,
                },
                Feedback::Discarded { start } => Event::Discarded {
                    start: nanos(start),
                },
            };

            write_event(&mut writer, &event)?;
        }

        write_event(&mut writer, &Event::Flushed { through })?;
        writer.flush()?;
        thread::sleep(Duration::from_millis(16));
    }
}

fn write_event(writer: &mut impl Write, event: &Event) -> Result<()> {
    serde_json::to_writer(&mut *writer, event)?;
    writer.write_all(b"\n")?;
    Ok(())
}
