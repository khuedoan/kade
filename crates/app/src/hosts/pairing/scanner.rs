//! Capture only while the invite field owns the scan task. Frames stay in memory.
use crate::actions::{ConnectionEntry, HostTask, Page, Palette};
use crate::window::overlay::Overlay;
use crate::window::{Desktop, with_progress};
use crate::workspace::{View, WorkspaceView};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use anyhow::Context as _;
use anyhow::{Result, bail};
use async_channel::Sender;
use gpui::{Context, RenderImage};
#[cfg(not(target_os = "ios"))]
use image::GrayImage;
use kade_client::connection::Destination;
use quircs::Quirc;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::io::Read;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::process::{Command, Stdio};
use std::sync::Arc;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "ios")]
use crate::camera::{HEIGHT, WIDTH};
#[cfg(not(target_os = "ios"))]
const WIDTH: usize = 640;
#[cfg(not(target_os = "ios"))]
const HEIGHT: usize = 480;

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn camera() -> Command {
    #[cfg(target_os = "macos")]
    {
        use std::env;
        if let Ok(app) = env::current_exe()
            && app.ends_with("Contents/MacOS/Kade")
        {
            return Command::new(app.with_file_name("../Helpers/KadeCamera"));
        }
        ffmpeg("avfoundation", "0:none")
    }
    #[cfg(not(target_os = "macos"))]
    ffmpeg("v4l2", "/dev/video0")
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn ffmpeg(format: &str, input: &str) -> Command {
    let mut camera = Command::new("ffmpeg");
    camera.args([
        "-nostdin",
        "-f",
        format,
        "-i",
        input,
        "-vf",
        "fps=6,scale=640:480:force_original_aspect_ratio=decrease,pad=640:480:(ow-iw)/2:(oh-ih)/2",
        "-pix_fmt",
        "gray",
        "-f",
        "rawvideo",
        "pipe:1",
    ]);
    camera
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn scan(updates: &Sender<Arc<RenderImage>>) -> Result<String> {
    let mut child = camera()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("Camera unavailable. Paste the invite code instead.")?;
    let frames = child.stdout.take().expect("piped camera");
    thread::scope(|scope| {
        let reader = scope.spawn(move || read_frames(frames, updates));
        let deadline = Instant::now() + Duration::from_secs(60);
        while !reader.is_finished() && !updates.is_closed() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        drop(child.kill());
        child.wait()?;
        if Instant::now() >= deadline {
            bail!("Scan timed out. Try again.");
        }
        reader.join().expect("camera reader")
    })
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn read_frames(mut input: impl Read, updates: &Sender<Arc<RenderImage>>) -> Result<String> {
    decode_frames(updates, WIDTH, HEIGHT, || {
        let mut pixels = vec![0; WIDTH * HEIGHT];
        input
            .read_exact(&mut pixels)
            .context("Cannot read the camera. Check camera access.")?;
        Ok(Some(pixels))
    })
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn scan(updates: &Sender<Arc<RenderImage>>) -> Result<String> {
    let camera = crate::camera::Camera::open(updates)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    decode_frames(updates, WIDTH, HEIGHT, || {
        if Instant::now() >= deadline {
            bail!("Scan timed out. Try again.");
        }
        camera.next()
    })
}

fn decode_frames(
    updates: &Sender<Arc<RenderImage>>,
    width: usize,
    height: usize,
    mut next: impl FnMut() -> Result<Option<Vec<u8>>>,
) -> Result<String> {
    let mut decoder = Quirc::default();
    while !updates.is_closed() {
        let Some(pixels) = next()? else { continue };
        for code in decoder.identify(width, height, &pixels).flatten() {
            if let Ok(data) = code.decode()
                && let Ok(text) = String::from_utf8(data.payload)
                && text
                    .parse::<Destination>()
                    .is_ok_and(|target| target.is_invitation())
            {
                return Ok(text);
            }
        }
        #[cfg(not(target_os = "ios"))]
        {
            let image = GrayImage::from_raw(width.try_into()?, height.try_into()?, pixels)
                .expect("complete camera frame");
            let rgba = image::DynamicImage::ImageLuma8(image).into_rgba8();
            let frame = Arc::new(RenderImage::from_frames([gpui::ImageFrame::from_bgra(
                rgba.width(),
                rgba.height(),
                rgba.into_raw(),
                Duration::ZERO,
            )?]));
            drop(updates.force_send(frame));
        }
    }
    bail!("Scan canceled")
}

impl View {
    pub(crate) const fn can_scan(&self, palette: &Palette) -> bool {
        self.native_io()
            && matches!(palette.page, Page::Connect(ConnectionEntry::Invite))
            && palette.can_switch()
    }
}

impl Overlay {
    pub(crate) fn stop_camera(&mut self) {
        if let Some(palette) = self.palette.as_mut().filter(|palette| palette.scanning()) {
            palette.host_task = HostTask::Idle;
            palette.notice = None;
        }
    }

    pub(crate) fn toggle_camera(&mut self, workspace: &WorkspaceView, cx: &Context<Desktop>) {
        let Some(palette) = self
            .palette
            .as_mut()
            .filter(|p| workspace.view().can_scan(p))
        else {
            return;
        };
        if palette.scanning() {
            self.stop_camera();
            return;
        }
        palette.notice = Some("Starting camera…".into());
        let task = with_progress(
            cx,
            scan,
            |app, frame| {
                if let Some(palette) = &mut app.overlay.palette
                    && let HostTask::Scanning { frame: current, .. } = &mut palette.host_task
                {
                    *current = Some(frame);
                    palette.notice = None;
                }
            },
            |app, result, cx| {
                let Some(palette) = app.overlay.palette.as_mut().filter(|p| p.scanning()) else {
                    return;
                };
                palette.host_task = HostTask::Idle;
                match result {
                    Ok(invitation) => {
                        palette.query = invitation.into();
                        app.overlay.submit_host_address(&app.workspace, cx);
                    }
                    Err(error) => palette.notice = Some(error.to_string()),
                }
                cx.notify();
            },
        );
        palette.host_task = HostTask::Scanning {
            _task: task,
            frame: None,
        };
    }
}

#[cfg(all(test, not(any(target_os = "ios", target_os = "android"))))]
mod tests {
    use super::*;

    fn frame(text: &str, width: usize, height: usize) -> Result<Vec<u8>> {
        let qr = crate::invitation_qr(text)?;
        let mut pixels = vec![255; width * height];
        let scale = height / (qr.len() + 8);
        for (y, row) in qr.iter().enumerate() {
            for (x, dark) in row.iter().enumerate() {
                if *dark {
                    for dy in 0..scale {
                        let offset = ((y + 4) * scale + dy) * width + (x + 4) * scale;
                        pixels[offset..offset + scale].fill(0);
                    }
                }
            }
        }
        Ok(pixels)
    }

    #[test]
    fn camera_ignores_unrelated_codes_and_stops_at_an_invitation() -> Result<()> {
        let code = "kadepair1.eyJpZCI6IjU4NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjYiLCJhZGRycyI6W10sImludml0ZSI6IkFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUEifQ";
        let mut frames = frame("ssh://example.org", WIDTH, HEIGHT)?;
        frames.extend(frame("kadepair1.invalid", WIDTH, HEIGHT)?);
        frames.extend(frame(code, WIDTH, HEIGHT)?);
        let (tx, rx) = async_channel::bounded(1);
        assert_eq!(read_frames(frames.as_slice(), &tx)?, code);
        assert_eq!(rx.len(), 1);
        let mut iphone = Some(frame(code, 960, 720)?);
        assert_eq!(
            decode_frames(&tx, 960, 720, || Ok(Some(
                iphone.take().expect("one frame")
            )))?,
            code
        );
        drop(rx);
        read_frames(frames.as_slice(), &tx).unwrap_err();
        Ok(())
    }
}
