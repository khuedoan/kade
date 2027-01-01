#!/usr/bin/env bash
set -euo pipefail

sdk="${ANDROID_HOME:-$PWD/target/android-sdk}"
if [[ ! -f "$sdk/platforms/android-36/android.jar" || ! -x "$sdk/build-tools/36.0.0/aapt2" ]]; then
    echo "Set ANDROID_HOME to an SDK with Android 36 and Build Tools 36.0.0." >&2
    exit 1
fi
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$sdk/ndk/29.0.14206865}"
case "$(uname)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
esac
llvm="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host"
export CC_aarch64_linux_android="$llvm/bin/aarch64-linux-android28-clang"
export CXX_aarch64_linux_android="$CC_aarch64_linux_android++"
export AR_aarch64_linux_android="$llvm/bin/llvm-ar"
if [[ ! -x "$CC_aarch64_linux_android" ]]; then
    echo "Install Android NDK r29 or set ANDROID_NDK_HOME." >&2
    exit 1
fi
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
out="${CARGO_TARGET_DIR:-target}/aarch64-linux-android/debug"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
archive="$out/ghostty/lib/libghostty-vt.a"
if [[ ! -f "$archive" ]]; then
    (
        cd "$out"
        mkdir -p source zig-deps
        tar -xzf "$GHOSTTY_SOURCE" --strip-components=1 -C source
        tar -xzf "$GHOSTTY_DEPS" --strip-components=1 -C zig-deps
        cd source
        zig build --system "$out/zig-deps" -Demit-lib-vt -Doptimize=ReleaseFast \
            -Dtarget=aarch64-linux-android -Dcpu=baseline -Dsimd=false \
            -Dversion-string="$(cat LIB_VERSION)" -Demit-xcframework=false \
            -Demit-themes=false --prefix ../ghostty
    )
fi
# Keep Zig's weak allocator stubs private so Rust uses Android libc.
export GHOSTTY_VT_LIB_DIR="$out/terminal"
mkdir -p "$GHOSTTY_VT_LIB_DIR"
if [[ ! -f "$GHOSTTY_VT_LIB_DIR/libghostty-vt.a" || "$archive" -nt "$GHOSTTY_VT_LIB_DIR/libghostty-vt.a" ]]; then
    "$llvm/bin/llvm-objcopy" --localize-symbol=calloc --localize-symbol=free \
        "$archive" "$GHOSTTY_VT_LIB_DIR/libghostty-vt.a"
fi
# The emulator Vulkan driver crashes on debug object labels.
cargo rustc --crate-type cdylib --config profile.dev.package.wgpu-types.debug-assertions=false --locked --lib --target aarch64-linux-android -p kade-app --message-format short

tools="$sdk/build-tools/36.0.0"
platform="$sdk/platforms/android-36/android.jar"
src=crates/app/android
java=.gpui/gpui-mobile/src/android/java/dev/gpui/mobile
tmp="$(mktemp -d "$out/apk.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/classes" "$tmp/lib/arm64-v8a"
javac --release 17 -classpath "$platform" -d "$tmp/classes" \
    .gpui/gpui-mobile/src/packages/clipboard/java/dev/gpui/mobile/GpuiClipboard.java \
    "$java"/Gpui{InputActivity,Credentials,Opener,PathPicker,PlatformView}.java
kotlinc -language-version 2.2 -jvm-target 17 -no-stdlib -classpath "$platform:$tmp/classes:$KOTLIN_STDLIB" \
    -d "$tmp/classes" "$src/KadeActivity.kt" "$src/KadeCamera.kt"
jar cf "$tmp/classes.jar" -C "$tmp/classes" .
unzip -p "$RUSTLS_ANDROID" classes.jar > "$tmp/verifier.jar"
"$tools/d8" --min-api 28 --lib "$platform" --output "$tmp" "$tmp/classes.jar" "$tmp/verifier.jar" "$KOTLIN_STDLIB"
"$tools/aapt2" link -I "$platform" --manifest "$src/AndroidManifest.xml" -o "$tmp/base.apk"
"$llvm/bin/llvm-strip" --strip-debug "$out/libkade_app.so" -o "$tmp/lib/arm64-v8a/libkade_mobile.so"
(
    cd "$tmp"
    zip -q base.apk classes.dex lib/arm64-v8a/libkade_mobile.so
)
"$tools/zipalign" -f 4 "$tmp/base.apk" "$tmp/aligned.apk"
key="$out/debug.keystore"
if [[ ! -f "$key" ]]; then
    keytool -genkeypair -keystore "$key" -storepass android -keypass android \
        -alias androiddebugkey -keyalg RSA -validity 10000 -dname "CN=Android Debug"
fi
"$tools/apksigner" sign --ks "$key" --ks-pass pass:android --out "$out/Kade.apk" "$tmp/aligned.apk"
"$tools/apksigner" verify "$out/Kade.apk"
echo "$out/Kade.apk"
