//! Launch the shared Kade workspace on iOS.

use std::process::ExitCode;

#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
mod capture {
    use kade_desktop::camera::{self, HEIGHT, WIDTH};

    unsafe extern "C" {
        fn kade_camera(token: i64, width: usize, height: usize);
    }

    pub(super) fn control(token: i64) -> Result<(), String> {
        // SAFETY: Camera.swift serializes requests and retains no Rust pointers.
        unsafe { kade_camera(token, WIDTH, HEIGHT) };
        Ok(())
    }

    #[unsafe(no_mangle)]
    extern "C" fn kade_preview(token: i64, base: *const u8, len: usize) {
        // SAFETY: Camera.swift owns this tightly packed BGRA buffer for the duration of the call.
        let bytes = unsafe { std::slice::from_raw_parts(base, len) };
        camera::preview(token, bytes.to_vec());
    }

    #[unsafe(no_mangle)]
    extern "C" fn kade_frame(token: i64, base: *const u8, stride: usize) {
        if base.is_null() || stride < WIDTH {
            camera::frame(token, Vec::new(), 0, 0);
            return;
        }
        let mut pixels = Vec::with_capacity(WIDTH * HEIGHT);
        for row in 0..HEIGHT {
            // SAFETY: Camera.swift checks the crop bounds and locks the plane until we return.
            pixels.extend_from_slice(unsafe {
                std::slice::from_raw_parts(base.add(row * stride), WIDTH)
            });
        }
        camera::frame(token, pixels, WIDTH, 0);
    }
}

// UIKit can unwind past the Rust frames before iOS takes its crash snapshot.
#[cfg(all(target_os = "ios", debug_assertions))]
fn record_panics() {
    use std::backtrace::Backtrace;
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::{env, fs, panic};

    let Some(home) = env::var_os("HOME") else {
        return;
    };
    let cache = PathBuf::from(home).join("Library/Caches");
    if fs::create_dir_all(&cache).is_err() {
        return;
    }
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // Omit the panic payload. It can include private workspace data.
        if let Ok(mut file) = fs::File::create(cache.join("kade-panic.txt")) {
            if let Some(location) = info.location() {
                let _ = writeln!(file, "{location}");
            }
            let _ = writeln!(file, "{}", Backtrace::force_capture());
        }
        previous(info);
    }));
}

#[cfg(target_os = "ios")]
fn main() -> ExitCode {
    use gpui_platform_ios::{StatusBarContentStyle, ios};

    #[cfg(debug_assertions)]
    record_panics();
    kade_desktop::camera::CONTROL.set(capture::control).unwrap();
    ios::set_status_bar_style(StatusBarContentStyle::Light);
    match kade_desktop::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "ios"))]
fn main() -> ExitCode {
    eprintln!("Use just ios for iPhone, just ios sim for Simulator, or just android for Android.");
    ExitCode::FAILURE
}
