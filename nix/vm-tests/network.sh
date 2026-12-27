#!/usr/bin/env bash
set -euo pipefail

driver=$(nix build .#network-driver --no-link --print-out-paths)
work=$(mktemp -d /tmp/kade-network.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
export KADE_VM_BIN="$work/bin"
profile=${CARGO_TARGET_DIR:-target}/debug
test_bin=$(cargo test --locked --workspace --test desktop-e2e --no-run --message-format=json |
    python3 -c '
import json, sys
binary, = {item["executable"] for item in map(json.loads, sys.stdin)
           if item["reason"] == "compiler-artifact" and item["target"]["name"] == "desktop-e2e"
           and item["executable"]}
print(binary)')
install -d -m 755 "$KADE_VM_BIN" "$KADE_VM_BIN/examples"
install -m 755 "$test_bin" "$KADE_VM_BIN/desktop-e2e"
install -m 644 tests/network-cases "$KADE_VM_BIN/"
ln -s /run/current-system/sw/bin/kade{,-desktop} "$KADE_VM_BIN/"
install -m 755 "$profile/examples/test_relay" "$KADE_VM_BIN/examples/"
declare -p PATH FONTCONFIG_FILE VK_DRIVER_FILES LD_LIBRARY_PATH > "$KADE_VM_BIN/env"
chmod 644 "$KADE_VM_BIN/env"
cd "$work"
# The driver creates the virtual switch socket in XDG_RUNTIME_DIR.
XDG_RUNTIME_DIR="$work" "$driver/bin/nixos-test-driver"
