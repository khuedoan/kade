//! One mobile camera stream. Ignore late callbacks from a previous scan.
use anyhow::{Result, bail};
use async_channel::Sender;
use gpui::RenderImage;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(target_os = "ios")]
/// Width of the 4:3 camera crop at 3x display scale.
pub(crate) const WIDTH: usize = 960;
#[cfg(target_os = "ios")]
/// Height of the 4:3 camera crop at 3x display scale.
pub(crate) const HEIGHT: usize = 720;

#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "Swift calls the camera callbacks through the C ABI"
)]
mod capture {
    use super::{HEIGHT, WIDTH};

    unsafe extern "C" {
        fn kade_camera(token: i64, width: usize, height: usize);
    }

    pub(super) fn control(token: i64) {
        // SAFETY: Camera.swift serializes requests and retains no Rust pointers.
        unsafe { kade_camera(token, WIDTH, HEIGHT) };
    }

    #[unsafe(no_mangle)]
    extern "C" fn kade_preview(token: i64, base: *const u8, len: usize) {
        // SAFETY: Camera.swift owns this tightly packed BGRA buffer for the duration of the call.
        let bytes = unsafe { std::slice::from_raw_parts(base, len) };
        super::preview(token, bytes.to_vec());
    }

    #[unsafe(no_mangle)]
    extern "C" fn kade_frame(token: i64, base: *const u8, stride: usize) {
        if base.is_null() || stride < WIDTH {
            super::frame(token, Vec::new(), 0, 0);
            return;
        }
        let mut pixels = Vec::with_capacity(WIDTH * HEIGHT);
        for row in 0..HEIGHT {
            // SAFETY: Camera.swift checks the crop bounds and locks the plane until we return.
            pixels.extend_from_slice(unsafe {
                std::slice::from_raw_parts(base.add(row * stride), WIDTH)
            });
        }
        super::frame(token, pixels, WIDTH, 0);
    }
}

static NEXT: AtomicI64 = AtomicI64::new(1);
struct Stream {
    id: i64,
    tx: SyncSender<Plane>,
    #[cfg(target_os = "ios")]
    updates: Sender<Arc<RenderImage>>,
}

static STREAM: Mutex<Option<Stream>> = Mutex::new(None);

#[cfg(target_os = "ios")]
/// Publish the newest preview without waiting for QR recognition.
fn preview(id: i64, pixels: Vec<u8>) {
    if let Ok(stream) = STREAM.lock()
        && let Some(stream) = &*stream
        && stream.id == id
        && let Ok(image) =
            gpui::ImageFrame::from_bgra(WIDTH as u32, HEIGHT as u32, pixels, Duration::ZERO)
    {
        let frame = Arc::new(RenderImage::from_frames([image]));
        drop(stream.updates.force_send(frame));
    }
}

/// Submit a grayscale frame, or an empty buffer if capture failed.
pub(crate) fn frame(id: i64, pixels: Vec<u8>, stride: usize, rotation: i32) {
    if let Ok(mut stream) = STREAM.lock()
        && let Some(current) = &*stream
        && current.id == id
    {
        #[cfg(target_os = "ios")]
        let valid = pixels.len() == WIDTH * HEIGHT && stride == WIDTH;
        #[cfg(not(target_os = "ios"))]
        let valid = stride >= 640 && pixels.len() >= stride.saturating_mul(479).saturating_add(640);
        if valid {
            drop(current.tx.try_send(Plane {
                pixels,
                stride,
                rotation,
            }));
        } else {
            *stream = None;
        }
    }
}

pub(crate) struct Camera {
    id: i64,
    frames: Receiver<Plane>,
}

impl Camera {
    pub(crate) fn open(_updates: &Sender<Arc<RenderImage>>) -> Result<Self> {
        let (tx, frames) = mpsc::sync_channel(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let camera = Self { id, frames };
        *STREAM
            .lock()
            .map_err(|_| anyhow::anyhow!("Camera unavailable."))? = Some(Stream {
            id,
            tx,
            #[cfg(target_os = "ios")]
            updates: _updates.clone(),
        });
        #[cfg(target_os = "ios")]
        capture::control(id);
        #[cfg(all(target_os = "android", not(test)))]
        crate::android::control(id).map_err(anyhow::Error::msg)?;
        Ok(camera)
    }

    pub(crate) fn next(&self) -> Result<Option<Vec<u8>>> {
        match self.frames.recv_timeout(Duration::from_millis(50)) {
            Ok(frame) => Ok(Some(frame.upright())),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                bail!("Cannot read the camera. Check camera access.")
            }
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        if let Ok(mut stream) = STREAM.lock()
            && stream.as_ref().is_some_and(|s| s.id == self.id)
        {
            *stream = None;
        }
        #[cfg(target_os = "ios")]
        capture::control(-self.id);
        #[cfg(all(target_os = "android", not(test)))]
        drop(crate::android::control(-self.id));
    }
}

struct Plane {
    pixels: Vec<u8>,
    stride: usize,
    rotation: i32,
}

impl Plane {
    #[cfg(target_os = "ios")]
    fn upright(self) -> Vec<u8> {
        debug_assert_eq!((self.stride, self.rotation), (WIDTH, 0));
        self.pixels
    }

    #[cfg(not(target_os = "ios"))]
    fn upright(self) -> Vec<u8> {
        let Self {
            pixels: bytes,
            stride,
            rotation,
        } = self;
        if rotation == 0 && stride == 640 && bytes.len() == 640 * 480 {
            return bytes;
        }
        // In portrait, center the desktop's 4:3 preview on the 480x640 image.
        let mut frame = vec![0; 640 * 480];
        for (index, pixel) in frame.iter_mut().enumerate() {
            let (x, y) = (index % 640, index / 640);
            let (u, v) = match rotation {
                90 => (140 + y * 3 / 4, 479 - x * 3 / 4),
                180 => (639 - x, 479 - y),
                270 => (499 - y * 3 / 4, x * 3 / 4),
                _ => (x, y),
            };
            *pixel = bytes[v * stride + u];
        }
        frame
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests {
    use super::*;

    #[test]
    fn scan_rejects_stale_frames_and_handles_padded_portrait_input() {
        let (updates, _rx) = async_channel::bounded(1);
        let first = Camera::open(&updates).unwrap();
        let second = Camera::open(&updates).unwrap();
        frame(first.id, Vec::new(), 0, 0);
        drop(first);
        let mut pixels = vec![0; 672 * 480];
        pixels[479 * 672 + 140] = 42;
        pixels[320] = 99;
        frame(second.id, pixels, 672, 90);
        let preview = second.next().unwrap().unwrap();
        assert_eq!(preview[0], 42);
        assert_eq!(preview[240 * 640 + 639], 99);
        frame(second.id, Vec::new(), 0, 0);
        second.next().unwrap_err();
    }
}
