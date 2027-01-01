//! Launch the shared Kade workspace on iOS.

use std::process::ExitCode;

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
    ios::set_status_bar_style(StatusBarContentStyle::Light);
    match kade_app::run() {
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
