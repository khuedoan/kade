#!/usr/bin/env bash
set -euo pipefail

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
stage=$(cd "$stage" && pwd -P)
mkdir "$stage/feed"
openssl genpkey -algorithm ED25519 -out "$stage/test.pem"
KADE_RELEASE_KEY=$(openssl pkey -in "$stage/test.pem" -pubout -outform DER |
    tail -c 32 | od -An -v -tx1 | tr -d ' \n')
KADE_RELEASE_FEED=$(python3 -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).as_uri() + "/")' "$stage/feed")
export KADE_RELEASE_KEY KADE_RELEASE_FEED
export CARGO_BUILD_BUILD_DIR="${CARGO_BUILD_BUILD_DIR:-${CARGO_TARGET_DIR:-$PWD/target}}"
export CARGO_TARGET_DIR="$stage/target"

cpu=$(uname -m)
if [[ $cpu = arm64 ]]; then cpu=aarch64; fi
case $(uname -s) in
    Darwin) target=macos-desktop-$cpu ;;
    Linux) target=linux-desktop-$cpu ;;
    *) echo 'Run this check on macOS or Linux.' >&2; exit 1 ;;
esac

for sequence in 1 2; do
    export KADE_RELEASE_SEQUENCE="$sequence"
    cargo build --locked -p kade-desktop --bin kade-desktop -p kade-cli --bin kade
    output=$CARGO_TARGET_DIR/debug
    pair=$stage/$sequence
    mkdir "$pair"
    if [[ $target = macos-* ]]; then
        bash crates/desktop/bundle-mac.sh "$output"
        mv "$output/Kade.app" "$pair/"
    else
        mkdir "$pair/bin"
        cp "$output/kade" "$output/kade-desktop" "$pair/bin/"
    fi
    version=$("$output/kade" --version)
    bash crates/release/pack.sh "$stage/feed" "$KADE_RELEASE_FEED" stable \
        "$target" "$sequence" "${version#kade }" "$pair" "$stage/test.pem"
done

KADE_RELEASE_SEQUENCE=1 cargo test --locked -p kade-desktop --lib \
    updates::installation::tests::prebuilt::switches_packaged_releases -- --ignored --exact
