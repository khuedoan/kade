#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${DEVELOPER_DIR:-}" && -d /Applications/Xcode.app/Contents/Developer ]]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
if ! xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1; then
    echo "Install Xcode in /Applications, or set DEVELOPER_DIR to its developer directory." >&2
    exit 1
fi
export DEVELOPER_DIR="${DEVELOPER_DIR:-$(xcode-select -p)}"

device="${1:-}"
if [[ "$device" != sim ]]; then
    devices="$(xcrun xcdevice list --timeout 3)"
    if [[ -z "$device" ]]; then
        phones="$(jq -r '.[] | select(.available and (.simulator == false) and
            .platform == "com.apple.platform.iphoneos" and (.modelCode | startswith("iPhone"))) | .identifier' <<<"$devices")"
        if [[ -z "$phones" ]]; then
            echo "Connect and unlock your iPhone, trust this Mac and enable Developer Mode. For Simulator, run just ios sim." >&2
            exit 1
        elif [[ "$phones" == *$'\n'* ]]; then
            echo "Multiple iPhones available. Run just ios <UDID> with one of these IDs:" >&2
            echo "$phones" >&2
            exit 1
        fi
        device="$phones"
    fi
    if ! jq -e --arg id "$device" 'any(.[]; .simulator and .identifier == $id)' <<<"$devices" >/dev/null; then
        derived="${CARGO_TARGET_DIR:-target}/ios-device"
        app="$derived/Build/Products/Release-iphoneos/Kade.app"
        source crates/app/ios/signing.sh
        ios_build "$device" "$derived"
        bundle="$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")"
        xcrun devicectl device install app --device "$device" "$app"
        xcrun devicectl device process launch --device "$device" --terminate-existing "$bundle"
        exit 0
    fi
fi

target=aarch64-apple-ios-sim
out="${CARGO_TARGET_DIR:-target}/$target/debug"
app="$out/Kade.app"
nix develop .#ios --command env DEVELOPER_DIR="$DEVELOPER_DIR" cargo build --locked -p kade-app --features ios --bin kade-mobile --target "$target"
mkdir -p "$app"
cp "$out/kade-mobile" crates/app/ios/Info.plist "$app/"
plutil -replace CFBundleIdentifier -string dev.kade.mobile "$app/Info.plist"
/usr/bin/codesign --force --sign - "$app"

if [[ "$device" == sim ]]; then
    device="$(xcrun simctl list devices available | awk -F '[()]' '/^    iPhone / { if (!first) first=$2; if ($4 == "Booted") active=$2 } END {print active ? active : first}')"
fi
if [[ -z "$device" ]]; then
    echo "Install an iOS simulator and create an iPhone in Xcode." >&2
    exit 1
fi
xcrun simctl bootstatus "$device" -b
xcrun simctl install "$device" "$app"
xcrun simctl launch --terminate-running-process "$device" dev.kade.mobile
if [[ -d "$DEVELOPER_DIR/Applications/Simulator.app" ]]; then
    open "$DEVELOPER_DIR/Applications/Simulator.app" --args -CurrentDeviceUDID "$device"
else
    open "$DEVELOPER_DIR/../Applications/DeviceHub.app"
fi
