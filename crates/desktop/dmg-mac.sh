#!/usr/bin/env bash
set -euo pipefail

export PATH=/usr/bin:/bin
release=${1:?Pass the Cargo release directory}
app=$release/Kade.app
output=$release/Kade.dmg
if [[ ! -d $app || -L $app || -L $output || -e $output && ! -f $output ]]; then
    echo "Expected a local Kade.app and a regular output file at $output" >&2
    exit 1
fi

stage=$(mktemp -d "$release/.kade-dmg.XXXXXXXX")
check=
mounted=
cleanup() {
    if [[ -n $mounted ]]; then
        hdiutil detach "$mounted" >/dev/null
    fi
    if [[ -n $check ]]; then
        rm -rf "$check"
    fi
    rm -rf "$stage"
}
trap cleanup EXIT

mkdir "$stage/files"
ditto "$app" "$stage/files/Kade.app"
ln -s /Applications "$stage/files/Applications"
image=$stage/Kade.dmg
hdiutil create -srcfolder "$stage/files" -volname Kade -fs HFS+ -format UDZO "$image" >/dev/null
hdiutil verify "$image" >/dev/null

check=$(mktemp -d "${TMPDIR:-/tmp}/kade-install.XXXXXXXX")
volume=$check/Volume
mkdir "$volume"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$volume" "$image" >/dev/null
mounted=$volume
if [[ $(readlink "$volume/Applications") != /Applications ]]; then
    echo "Missing Applications link in $image" >&2
    exit 1
fi
ditto "$volume/Kade.app" "$check/Kade.app"
hdiutil detach "$volume" >/dev/null
mounted=

diff -qr "$app" "$check/Kade.app"
bash crates/desktop/verify-mac.sh "$check/Kade.app"
pdf=$check/Kade.app/Contents/Helpers/KadePDF
pages=$(env -i "$pdf" count crates/desktop/tests/desktop-e2e/two-pages.pdf)
if [[ $pages != "Pages: 2" ]]; then
    echo "The installed KadePDF helper could not read the test PDF" >&2
    exit 1
fi

mv -f "$image" "$output"
echo "Built $output for local use"
