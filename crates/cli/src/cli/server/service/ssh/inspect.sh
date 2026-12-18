set -eu

check_home
uname -m
if [ -e "$directory" ] || [ -L "$directory" ]; then
    check_directory
    if [ -e "$binary" ] || [ -L "$binary" ]; then
        check_binary
        actual=$(sha256sum < "$binary") || fail 'Cannot verify the installed executable'
        digest=${actual%% *}
        printf '%s\n' "$digest"
        evidence="$directory/release.$digest.json"
        if [ -e "$evidence" ] || [ -L "$evidence" ]; then
            [ ! -L "$evidence" ] && [ -f "$evidence" ] && [ -s "$evidence" ] &&
                [ "$(stat -c '%u:%a' -- "$evidence")" = "$(id -u):600" ] ||
                fail 'Expected a private signed release record owned by the SSH user'
            head -c "$1" -- "$evidence"
        fi
        exit 0
    fi
fi
printf '%s\n' -
