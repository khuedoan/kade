//! Android `NativeActivity` entry point for the shared workspace.
#![cfg(target_os = "android")]

use gpui_mobile::android::jni as platform;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JByteArray, JClass, JObject};
use jni::{EnvUnowned, jni_mangle};

fn control(token: i64) -> Result<(), String> {
    platform::with_env(|env| {
        let activity = platform::activity(env)?;
        env.call_method(
            &activity,
            jni::jni_str!("camera"),
            jni::jni_sig!("(J)V"),
            &[jni::JValue::Long(token)],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// Receive the luminance plane from Android `Camera2`.
#[jni_mangle("dev.kade.mobile.KadeCamera")]
pub fn frame<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    token: i64,
    pixels: JByteArray<'local>,
    stride: i32,
    rotation: i32,
) {
    env.with_env(|env| {
        let bytes = env.convert_byte_array(pixels)?;
        kade_desktop::camera::frame(token, bytes, stride as usize, rotation);
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<ThrowRuntimeExAndDefault>();
}

/// Initialize Android certificate verification before the first connection.
#[jni_mangle("dev.kade.mobile.KadeActivity")]
pub fn init<'local>(
    mut env: EnvUnowned<'local>,
    _activity: JObject<'local>,
    context: JObject<'local>,
) {
    env.with_env(|env| rustls_platform_verifier::android::init_with_env(env, context))
        .resolve::<ThrowRuntimeExAndDefault>();
}

// SAFETY: This library supplies the single entry point required by android-activity.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    kade_desktop::camera::CONTROL.set(control).unwrap();
    platform::install_panic_hook();
    platform::init_platform(&app);
    let Some(platform) = platform::shared_platform() else {
        eprintln!("Cannot initialize the Android platform");
        return;
    };
    if let Err(error) = kade_desktop::run(gpui::Application::with_platform(platform.into_rc())) {
        eprintln!("{error:#}");
    }
}
