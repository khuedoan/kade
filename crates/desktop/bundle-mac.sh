#!/usr/bin/env bash
set -euo pipefail

export PATH=/usr/bin:/bin
shortcuts_developer_dir=${DEVELOPER_DIR-}
unset DEVELOPER_DIR SDKROOT
release=${1:?Pass the Cargo release directory}
sign_identity=${KADE_MAC_SIGN_IDENTITY:--}
source_bin=$release/kade-desktop
server_bin=$release/kade
output=$release/Kade.app
stage=$(mktemp -d "$release/.kade.XXXXXXXX")
stage=$(cd "$stage" && pwd -P)
app=$stage/Kade.app
contents=$app/Contents
binary=$contents/MacOS/Kade
info=$contents/Info.plist

cleanup() {
    if [[ -d $stage/previous && ! -e $output ]]; then
        mv "$stage/previous" "$output"
    fi
    rm -rf "$stage"
}
trap cleanup EXIT

mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$source_bin" "$binary"
assets=crates/desktop/assets
mkdir "$stage/Kade.iconset"
xcrun --sdk macosx swift crates/desktop/mac/icon.swift "$assets/icons/terminal.svg" "$stage/Kade.iconset"
iconutil -c icns "$stage/Kade.iconset" -o "$contents/Resources/Kade.icns"
install -m 644 crates/desktop/mac/Kade.sdef "$contents/Resources/Kade.sdef"
install -m 644 "$assets/Lucide-LICENSE" "$contents/Resources/Lucide-LICENSE"
version=$("$source_bin" --version)
[[ $version == "kade-desktop "* ]] || { echo "Expected a Kade build at $source_bin" >&2; exit 1; }
minimum=$(otool -l "$binary" | awk '$1 == "minos" {print $2}')
build=$(git rev-list --count HEAD 2>/dev/null || echo 1)
if revision=$(git rev-parse --verify HEAD 2>/dev/null) && git diff --quiet HEAD --; then
    printf '%s\n' "$revision" > "$contents/Resources/kade-revision"
fi

mkdir "$contents/Helpers"
install -m 755 "$server_bin" "$contents/Helpers/kade"
codesign --force --sign "$sign_identity" "$contents/Helpers/kade"
pdf=$contents/Helpers/KadePDF
xcrun --sdk macosx swiftc -target "$(lipo -archs "$binary")-apple-macosx${minimum:?Missing macOS deployment target}" \
    -O crates/desktop/mac/pdf.swift -o "$pdf"
codesign --force --sign "$sign_identity" "$pdf"
camera=$contents/Helpers/KadeCamera
xcrun --sdk macosx swiftc -target "$(lipo -archs "$binary")-apple-macosx$minimum" \
    -O crates/desktop/mac/camera.swift -o "$camera"
codesign --force --sign "$sign_identity" "$camera"

install -m 644 crates/desktop/Info.plist "$info"
plutil -insert CFBundleExecutable -string Kade "$info"
plutil -insert CFBundleIconFile -string Kade.icns "$info"
plutil -insert CFBundleIdentifier -string dev.kade "$info"
plutil -insert CFBundleInfoDictionaryVersion -string 6.0 "$info"
plutil -insert CFBundlePackageType -string APPL "$info"
plutil -insert CFBundleShortVersionString -string "${version#kade-desktop }" "$info"
plutil -insert CFBundleVersion -string "$build" "$info"
plutil -insert LSMinimumSystemVersion -string "$minimum" "$info"
plutil -insert NSAppleScriptEnabled -bool true "$info"
plutil -insert OSAScriptingDefinition -string Kade.sdef "$info"
plutil -insert NSHighResolutionCapable -bool true "$info"
plutil -lint "$info"

DEVELOPER_DIR="$shortcuts_developer_dir" bash crates/desktop/mac/shortcuts-metadata.sh "$contents" "$stage" "$minimum"
codesign --force --sign "$sign_identity" "$app"
bash crates/desktop/verify-mac.sh "$app"

if [[ -e $output || -L $output ]]; then
    if [[ -L $output || $(plutil -extract CFBundleIdentifier raw "$output/Contents/Info.plist") != dev.kade ]]; then
        echo "Refusing to replace $output" >&2
        exit 1
    fi
    mv "$output" "$stage/previous"
fi
mv "$app" "$output"
echo "Built $output"
