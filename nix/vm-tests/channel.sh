#!/usr/bin/env bash
set -euo pipefail

host=$1
cpu=$2
key=$(mktemp)
trap 'rm -f "$key"' EXIT
openssl genpkey -algorithm Ed25519 -out "$key"
public=$(openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n')

export KADE_RELEASE_FEED=file:///var/lib/kade-test-feed/
export KADE_RELEASE_KEY="$public"
export KADE_RELEASE_SEQUENCE=1
cargo build --release --locked -p kade-cli --bin kade --message-format=json > channel.json
executable=$(jq -r 'select(.reason == "compiler-artifact" and .target.name == "kade" and .executable != null) | .executable' channel.json)
cp "$executable" channel-client
mkdir test-feed
CARGO_PROFILE=release bash crates/release/pack.sh test-feed "$KADE_RELEASE_FEED" stable \
    "linux-host-$cpu" 2 0.1.0 "$host" "$key"
cat "$host" > changed-host
printf 'signed upgrade fixture\n' >> changed-host
CARGO_PROFILE=release bash crates/release/pack.sh test-feed "$KADE_RELEASE_FEED" stable \
    "linux-host-$cpu" 3 0.1.0 changed-host "$key"
offer="test-feed/stable/linux-host-$cpu.json"
record="test-feed/releases/3/linux-host-$cpu.json"
[[ ! $offer -ef $record ]]
cp "test-feed/releases/2/linux-host-$cpu.json" "$offer"
[[ $(jq '.payload | fromjson | .sequence' "$record") == 3 ]]
