use crate::fixture;
use anyhow::{Context as _, Result, ensure};
use std::fs::File;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Region {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub(super) struct Capture {
    queue: EventQueue<CaptureState>,
    state: CaptureState,
    manager: manager::ZwlrScreencopyManagerV1,
    output: wl_output::WlOutput,
}

impl Capture {
    pub(super) fn connect(socket: &Path) -> Result<Self> {
        let connection = Connection::from_socket(UnixStream::connect(socket)?)?;
        let (globals, queue) = registry_queue_init::<CaptureState>(&connection)?;
        let handle = queue.handle();

        Ok(Self {
            manager: globals.bind(&handle, 1..=1, ())?,
            output: globals.bind(&handle, 1..=1, ())?,
            state: CaptureState {
                shm: globals.bind(&handle, 1..=1, ())?,
                pixel: tempfile::tempfile()?,
                buffer: None,
                ready: None,
                inverted: false,
            },
            queue,
        })
    }

    pub(super) fn wait_for(
        &mut self,
        region: Region,
        expected: impl Fn(&[u32]) -> bool,
    ) -> Result<Duration> {
        self.wait_until(region, expected, Instant::now() + Duration::from_secs(2))
    }

    pub(super) fn wait_until(
        &mut self,
        region: Region,
        expected: impl Fn(&[u32]) -> bool,
        deadline: Instant,
    ) -> Result<Duration> {
        loop {
            let (at, colors) = self.sample(region, deadline)?;
            ensure!(
                Instant::now() < deadline,
                "Expected frame did not appear in {region:?}; first pixel #{:06x}",
                colors[0],
            );

            if expected(colors) {
                return Ok(at);
            }
        }
    }

    pub(super) fn sample(
        &mut self,
        region: Region,
        deadline: Instant,
    ) -> Result<(Duration, &[u32])> {
        ensure!(
            Instant::now() < deadline,
            "Frame deadline elapsed before capture"
        );

        self.state.inverted = false;
        let request = self.manager.capture_output_region(
            0,
            &self.output,
            region.x,
            region.y,
            region.width,
            region.height,
            &self.queue.handle(),
            (),
        );

        loop {
            self.queue.dispatch_pending(&mut self.state)?;

            if let Some(result) = self.state.ready.take() {
                request.destroy();
                return Ok((result?, self.state.colors()?));
            }

            ensure!(Instant::now() < deadline, "Timed out reading a Sway frame");
            self.queue.flush()?;

            if let Some(guard) = self.queue.prepare_read()
                && fixture::readable(&guard.connection_fd(), 50)?
            {
                guard.read()?;
            }
        }
    }
}

struct CaptureState {
    shm: wl_shm::WlShm,
    pixel: File,
    buffer: Option<Buffer>,
    ready: Option<Result<Duration>>,
    inverted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BufferLayout {
    width: u32,
    height: u32,
    stride: u32,
    format: wl_shm::Format,
}

struct Buffer {
    proxy: wl_buffer::WlBuffer,
    layout: BufferLayout,
    bytes: Vec<u8>,
    colors: Vec<u32>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for CaptureState {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(CaptureState: ignore wl_shm::WlShm);
delegate_noop!(CaptureState: ignore wl_shm_pool::WlShmPool);
delegate_noop!(CaptureState: ignore wl_buffer::WlBuffer);
delegate_noop!(CaptureState: ignore wl_output::WlOutput);
delegate_noop!(CaptureState: ignore manager::ZwlrScreencopyManagerV1);

impl Dispatch<frame::ZwlrScreencopyFrameV1, ()> for CaptureState {
    fn event(
        state: &mut Self,
        frame: &frame::ZwlrScreencopyFrameV1,
        event: frame::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                let copied = format
                    .into_result()
                    .map_err(anyhow::Error::from)
                    .and_then(|format| {
                        state.copy(
                            frame,
                            BufferLayout {
                                width,
                                height,
                                stride,
                                format,
                            },
                            handle,
                        )
                    });

                if let Err(error) = copied {
                    state.ready = Some(Err(error));
                }
            }
            frame::Event::Flags { flags } => match flags.into_result() {
                Ok(flags) => state.inverted = flags.contains(frame::Flags::YInvert),
                Err(error) => state.ready = Some(Err(error.into())),
            },
            frame::Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                let seconds = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                state.ready = Some(Ok(Duration::new(seconds, tv_nsec)));
            }
            frame::Event::Failed => state.ready = Some(Err(anyhow::anyhow!("Sway capture failed"))),
            _ => {}
        }
    }
}

impl CaptureState {
    fn copy(
        &mut self,
        frame: &frame::ZwlrScreencopyFrameV1,
        layout: BufferLayout,
        handle: &QueueHandle<Self>,
    ) -> Result<()> {
        use std::os::fd::AsFd as _;

        let BufferLayout {
            width,
            height,
            stride,
            format,
        } = layout;
        ensure!(
            matches!(
                format,
                wl_shm::Format::Xrgb8888
                    | wl_shm::Format::Argb8888
                    | wl_shm::Format::Xbgr8888
                    | wl_shm::Format::Abgr8888
            ) && width > 0
                && height > 0
                && u64::from(stride) >= u64::from(width) * 4,
            "Unexpected capture format or size: {format:?}, {width}×{height}, stride {stride}"
        );

        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.layout != layout)
        {
            if let Some(buffer) = self.buffer.take() {
                buffer.proxy.destroy();
            }

            let size = i32::try_from(u64::from(height) * u64::from(stride))?;
            self.pixel.set_len(size.try_into()?)?;
            let pool = self.shm.create_pool(self.pixel.as_fd(), size, handle, ());
            let proxy = pool.create_buffer(
                0,
                width.try_into()?,
                height.try_into()?,
                stride.try_into()?,
                format,
                handle,
                (),
            );

            self.buffer = Some(Buffer {
                proxy,
                layout,
                bytes: vec![0; size.try_into()?],
                colors: Vec::with_capacity((u64::from(width) * u64::from(height)).try_into()?),
            });
            pool.destroy();
        }

        frame.copy(
            &self
                .buffer
                .as_ref()
                .context("Missing capture buffer")?
                .proxy,
        );
        Ok(())
    }

    fn colors(&mut self) -> Result<&[u32]> {
        use std::os::unix::fs::FileExt as _;

        let buffer = self.buffer.as_mut().context("Missing capture buffer")?;
        self.pixel.read_exact_at(&mut buffer.bytes, 0)?;

        buffer.colors.clear();
        let swap_red_blue = matches!(
            buffer.layout.format,
            wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888
        );

        let stride = buffer.layout.stride as usize;
        let height = buffer.layout.height as usize;
        for index in 0..height {
            let y = if self.inverted {
                height - index - 1
            } else {
                index
            };
            let row = &buffer.bytes[y * stride..][..stride];
            for &pixel in row[..buffer.layout.width as usize * 4].as_chunks::<4>().0 {
                let [_, high, green, low] = u32::from_ne_bytes(pixel).to_be_bytes();
                let rgb = if swap_red_blue {
                    [0, low, green, high]
                } else {
                    [0, high, green, low]
                };
                buffer.colors.push(u32::from_be_bytes(rgb));
            }
        }

        Ok(&buffer.colors)
    }
}
