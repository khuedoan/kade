fail() { printf '%s\n' "$1" >&2; exit 1; }
directory="$HOME/.kade-ssh"
binary="$directory/kade"
check_home() {
    case "${HOME:-}" in
        /*) ;;
        *) fail 'Kade requires an absolute home directory' ;;
    esac
    home=$(stat -Lc '%u:%a' -- "$HOME") || fail 'Cannot inspect the SSH home directory'
    case "$home" in
        *[2367]?|*[2367]) fail 'The SSH home directory must be writable only by its owner' ;;
        "$(id -u):"*) ;;
        *) fail 'The SSH home directory must be owned by the SSH user' ;;
    esac
}
check_directory() {
    [ ! -L "$directory" ] && [ -d "$directory" ] &&
        [ "$(stat -c '%u:%a' -- "$directory")" = "$(id -u):700" ] ||
        fail 'The Kade upload directory must be owned by the SSH user and have mode 0700'
}
check_binary() {
    [ ! -L "$binary" ] && [ -f "$binary" ] &&
        [ "$(stat -c '%u:%a' -- "$binary")" = "$(id -u):700" ] ||
        fail 'The Kade upload path must contain a regular executable owned by the SSH user with mode 0700'
}

use_existing_binary() {
    if [ -e "$directory" ] || [ -L "$directory" ]; then
        check_home
        check_directory
        if [ -e "$binary" ] || [ -L "$binary" ]; then
            check_binary
        else
            binary=kade
        fi
    else
        binary=kade
    fi
    if [ "$binary" = kade ]; then
        command -v kade >/dev/null || return 127
    fi
}
