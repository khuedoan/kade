#!/usr/bin/env bash
set -euo pipefail

cd "$SRCROOT/../../.."
export PATH="/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:$HOME/.nix-profile/bin:$PATH"
target=aarch64-apple-ios
if [[ "$PLATFORM_NAME" == iphonesimulator ]]; then
    target=aarch64-apple-ios-sim
fi
nix develop .#ios --command env DEVELOPER_DIR="$DEVELOPER_DIR" \
    cargo build --locked --target "$target" -p kade-app --features ios --bin kade-mobile
install -m 755 "${CARGO_TARGET_DIR:-target}/$target/debug/kade-mobile" "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
