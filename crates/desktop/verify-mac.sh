#!/usr/bin/env bash
set -euo pipefail

export PATH=/usr/bin:/bin
unset DEVELOPER_DIR SDKROOT
app=${1:?Pass the Kade app bundle}
feed_url=${2-${KADE_RELEASE_FEED-}}
contents=$app/Contents
binary=$contents/MacOS/Kade
pdf=$contents/Helpers/KadePDF
info=$contents/Info.plist

verify_shortcuts() {
    local metadata=$contents/Resources/Metadata.appintents
    local actions=$metadata/extract.actionsdata
    local version_file=$metadata/version.json
    local version intent

    if [[ ! -e $metadata && ! -L $metadata ]]; then
        case $feed_url in
            ''|[Ff][Ii][Ll][Ee]:/*) return 0 ;;
        esac
        echo "Missing App Intents metadata in $app. Build with full Xcode for a release feed." >&2
        return 1
    fi

    if [[ -L $metadata || -L $actions || -L $version_file ||
          ! -f $actions || ! -s $actions || ! -f $version_file || ! -s $version_file ]]; then
        echo "Missing or empty App Intents metadata files in $metadata" >&2
        return 1
    fi
    if ! version=$(plutil -extract version raw -expect string "$version_file") || [[ -z $version ]]; then
        echo "Invalid App Intents metadata version in $version_file" >&2
        return 1
    fi

    for intent in GetKadeSessions OpenKadeSession NewKadeSession RunKadeAction RunKadeCommand OpenFoldersInKade; do
        if [[ $(plutil -extract "actions.$intent.identifier" raw -expect string "$actions" 2>/dev/null) != "$intent" ||
              $(plutil -extract "actions.$intent.isDiscoverable" raw -expect bool "$actions" 2>/dev/null) != true ]]; then
            echo "App Intents metadata must include the discoverable action $intent in $actions" >&2
            return 1
        fi
    done
}

codesign --verify --deep --strict "$app"
if [[ $(plutil -extract CFBundleIdentifier raw "$info") != dev.kade ||
      $(plutil -extract CFBundleExecutable raw "$info") != Kade ]]; then
    echo "Unexpected Kade app identity at $app" >&2
    exit 1
fi
verify_shortcuts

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

dictionary=$(plutil -extract OSAScriptingDefinition raw "$info")
[[ $(plutil -extract NSAppleScriptEnabled raw "$info") == true ]]
xmllint --nonet --noout --valid "$contents/Resources/$dictionary"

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
