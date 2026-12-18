set -eu

IFS=' ' read -r machine bytes protocol version fingerprint expected evidence_bytes
for number in "$bytes" "$protocol" "$evidence_bytes"; do
    case "$number" in
        ''|*[!0-9]*) fail 'Invalid executable metadata' ;;
    esac
done
[ "$(uname -m)" = "$machine" ] || fail "The Linux host requires a different CPU architecture"
require_systemctl
systemctl --user show-environment >/dev/null || fail 'The Linux host needs a running systemd user manager'

check_home
umask 077
if [ ! -d "$directory" ]; then
    mkdir -- "$directory" || test -d "$directory"
fi
check_directory
stage=$(mktemp -d -- "$directory/stage.XXXXXXXXXX")
staged="$stage/kade"
evidence="$stage/release.json"
trap 'rm -f -- "$staged" "$evidence"; rmdir -- "$stage"' 0
trap 'exit 1' HUP INT TERM

if [ "$evidence_bytes" -gt 0 ]; then
    head -c "$evidence_bytes" > "$evidence"
    [ "$(wc -c < "$evidence")" -eq "$evidence_bytes" ] || fail 'Incomplete signed release record'
fi
cat > "$staged"
[ "$(wc -c < "$staged")" -eq "$bytes" ] || fail 'Incomplete Kade executable transfer'
actual=$(sha256sum < "$staged") || fail 'Cannot verify the transferred executable'
[ "${actual%% *}" = "$fingerprint" ] || fail 'The transferred executable does not match the local file'
chmod 700 -- "$staged"
[ "$("$staged" --version)" = "kade $version" ] || fail 'The Linux executable must run on this host and match the expected version'
methods=$("$staged" api methods) || fail 'Cannot read the workspace protocol from the Linux executable'
printf '%s\n' "$methods" | grep -Eq '"protocol": *'"$protocol"' *[,}]' ||
    fail 'The Linux executable uses a different workspace protocol'

if [ "$evidence_bytes" -gt 0 ]; then
    if "$staged" server install-stage --help >/dev/null 2>&1; then
        "$staged" server install-stage signed "$expected" "$@"
    else
        "$staged" server install "$@" --install-signed-upload "$expected"
    fi
    exit
fi
if [ "$expected" != - ]; then
    if "$staged" server install-stage --help >/dev/null 2>&1; then
        "$staged" server install-stage replace "$expected" "$@"
    else
        "$staged" server install "$@" --replace-upload "$expected"
    fi
    exit
fi

if [ -e "$binary" ] || ! ln -T -- "$staged" "$binary"; then
    check_binary
    cmp -s -- "$staged" "$binary" || fail 'A different Kade executable is already installed here. Use --replace-binary with the previous Linux build'
fi
printf 'Kade executable is ready at %s\n' "$binary"
