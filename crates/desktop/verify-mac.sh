#!/usr/bin/env bash
set -euo pipefail

export PATH=/usr/bin:/bin
unset DEVELOPER_DIR SDKROOT
app=${1:?Pass the Kade app bundle}
contents=$app/Contents
binary=$contents/MacOS/Kade
pdf=$contents/Helpers/KadePDF
info=$contents/Info.plist

codesign --verify --deep --strict "$app"
if [[ $(plutil -extract CFBundleIdentifier raw "$info") != dev.kade ||
      $(plutil -extract CFBundleExecutable raw "$info") != Kade ]]; then
    echo "Unexpected Kade app identity at $app" >&2
    exit 1
fi

purposes=(
    NSAppleEventsUsageDescription
    NSAudioCaptureUsageDescription
    NSBluetoothAlwaysUsageDescription
    NSCalendarsFullAccessUsageDescription
    NSCalendarsUsageDescription
    NSCalendarsWriteOnlyAccessUsageDescription
    NSCameraUsageDescription
    NSContactsUsageDescription
    NSLocalNetworkUsageDescription
    NSLocationUsageDescription
    NSMicrophoneUsageDescription
    NSPhotoLibraryUsageDescription
    NSRemindersFullAccessUsageDescription
    NSRemindersUsageDescription
)
for key in "${purposes[@]}"; do
    if ! reason=$(plutil -extract "$key" raw -expect string "$info") || [[ $reason != *[![:space:]]* ]]; then
        echo "Missing privacy description $key in $info" >&2
        exit 1
    fi
done

[[ $(plutil -extract NSUserActivityTypes.0 raw "$info") == dev.kade.handoff.pane ]]
[[ $(plutil -extract CFBundleURLTypes.0.CFBundleURLSchemes.0 raw "$info") == kade ]]

otool -l "$binary" "$pdf" "$contents/Helpers/kade" "$contents/Helpers/KadeCamera" | awk '
    ($1 == "name" || $1 == "path") && $2 !~ /^\/(System\/Library|usr\/lib)\// {
        print "External library or search path " $2 > "/dev/stderr"
        exit 1
    }
'

version=$(plutil -extract CFBundleShortVersionString raw "$info")
actual=$(env -i PATH=/usr/bin:/bin "$binary" --version)
server=$(env -i PATH=/usr/bin:/bin "$contents/Helpers/kade" --version)
if [[ $actual != "kade-desktop $version" || $server != "kade $version" ]]; then
    echo "Kade version differs from the bundle version $version" >&2
    exit 1
fi
