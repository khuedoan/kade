#!/usr/bin/env bash
set -euo pipefail

export PATH=/usr/bin:/bin
unset SDKROOT
contents=${1:?Pass the bundle Contents directory}
scratch=${2:?Pass the private staging directory}
minimum=${3:?Pass the macOS deployment target}
if ! swiftc=$(xcrun --sdk macosx --find swiftc 2>/dev/null); then
    unset DEVELOPER_DIR
    swiftc=$(xcrun --sdk macosx --find swiftc)
fi
if ! processor=$(xcrun --sdk macosx --find appintentsmetadataprocessor 2>/dev/null); then
    echo "This bundle has no native Shortcuts actions. The selected Apple toolchain has no appintentsmetadataprocessor." >&2
    exit 0
fi

source="$PWD/crates/desktop/mac/Shortcuts.swift"
binary=$contents/MacOS/Kade
resources=$contents/Resources
sdk=$(xcrun --sdk macosx --show-sdk-path)
target="$(lipo -archs "$binary")-apple-macosx$minimum"
version=$(xcodebuild -version | awk '/^Build version / {print $3}')
bundle_id=$(plutil -extract CFBundleIdentifier raw "$contents/Info.plist")
values=$scratch/Shortcuts.swiftconstvalues
protocols=$scratch/ShortcutsProtocols.json
printf '%s\n' '["AppIntent","AppEntity","EntityQuery","EntityStringQuery","DynamicOptionsProvider"]' > "$protocols"
printf '%s\n' "$source" > "$scratch/ShortcutsSources"
printf '%s\n' "$values" > "$scratch/ShortcutsValues"

"$swiftc" -sdk "$sdk" -target "$target" -O -parse-as-library \
    -module-name KadeShortcuts -emit-object "$source" -o "$scratch/Shortcuts.o" \
    -emit-const-values-path "$values" -Xfrontend -const-gather-protocols-file -Xfrontend "$protocols"

"$processor" --toolchain-dir "${swiftc%/usr/bin/swiftc}" \
    --module-name KadeShortcuts --sdk-root "$sdk" --xcode-version "$version" \
    --platform-family macOS --deployment-target "$minimum" --bundle-identifier "$bundle_id" \
    --output "$resources" --target-triple "$target" --binary-file "$binary" \
    --source-file-list "$scratch/ShortcutsSources" --swift-const-vals-list "$scratch/ShortcutsValues" \
    --compile-time-extraction --deployment-aware-processing --no-app-shortcuts-localization

if [[ ! -d $resources/Metadata.appintents ]]; then
    echo "Xcode did not produce App Intents metadata in $resources" >&2
    exit 1
fi
