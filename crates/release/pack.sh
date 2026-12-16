#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 8 ]]; then
    echo 'Usage: pack.sh FEED_DIR FEED_URL CHANNEL TARGET SEQUENCE VERSION INPUT PRIVATE_KEY_PEM' >&2
    exit 2
fi

feed_dir=$1
feed_url=$2
channel=$3
target=$4
sequence=$5
version=$6
input=$7
key=$8

[[ -d $feed_dir ]] || { echo 'Create the local feed directory first' >&2; exit 1; }
[[ $sequence =~ ^[1-9][0-9]*$ ]] || { echo 'Use a positive release number without leading zeroes' >&2; exit 1; }
umask 022
stage=$(mktemp -d "$feed_dir/.pack.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

cargo build --profile "${CARGO_PROFILE:-dev}" --locked --quiet -p kade-release --example pack --message-format=json-render-diagnostics > "$stage/build.json"
binary=$(python3 - "$stage/build.json" <<'PYTHON'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as messages:
    for line in messages:
        message = json.loads(line)
        if (message.get("reason") == "compiler-artifact"
                and message["target"]["name"] == "pack"
                and message["target"]["kind"] == ["example"]):
            print(message["executable"])
            break
    else:
        raise SystemExit("Cargo did not produce the release packer")
PYTHON
)
cp -- "$binary" "$stage/pack"
digest=$("$stage/pack" "$feed_url" "$channel" "$target" "$sequence" "$version" "$input" "$stage")
if [[ $target == macos-desktop-* ]]; then
    mkdir "$stage/check"
    /usr/bin/tar -xzf "$stage/artifact" -C "$stage/check"
    bash "$(dirname "$0")/../desktop/verify-mac.sh" "$stage/check/Kade.app" "$feed_url"
fi

openssl pkeyutl -sign -rawin -inkey "$key" -in "$stage/payload.json" -out "$stage/signature"
python3 - "$stage" <<'PY'
import json
import sys
from pathlib import Path

stage = Path(sys.argv[1])
signature = (stage / "signature").read_bytes()
if len(signature) != 64:
    raise SystemExit("Use an Ed25519 signing key")
envelope = {
    "payload": (stage / "payload.json").read_text(encoding="utf-8"),
    "signature": signature.hex(),
}
(stage / "offer.json").write_text(json.dumps(envelope, separators=(",", ":")), encoding="utf-8")
PY

record=$feed_dir/releases/$sequence/$target.json
offer=$feed_dir/$channel/$target.json
artifact=$feed_dir/artifacts/$digest
mkdir -p "$feed_dir/artifacts" "$feed_dir/$channel" "$feed_dir/releases/$sequence"

if [[ -e $offer ]]; then
    python3 - "$offer" "$sequence" "$digest" <<'PY'
import json
import sys
from pathlib import Path

path, number, digest = sys.argv[1:]
record = json.loads(json.loads(Path(path).read_text(encoding="utf-8"))["payload"])
if record["sequence"] > int(number) or (record["sequence"] == int(number) and record["sha256"] != digest):
    raise SystemExit("Use a new release number for changed bytes")
PY
fi
if ! ln "$stage/artifact" "$artifact" 2>/dev/null; then
    cmp -s "$stage/artifact" "$artifact"
fi
if ! ln "$stage/offer.json" "$record" 2>/dev/null; then
    cmp -s "$stage/offer.json" "$record" || { echo 'The release record already exists with different contents' >&2; exit 1; }
fi
cp -- "$stage/offer.json" "$stage/channel.json"
mv -f -- "$stage/channel.json" "$offer"
printf '%s\n' "$offer"
