case "${SHELL##*/}" in
    bash)
        set -m
        case "$OSTYPE" in
            darwin*)
                if [ -r /etc/profile ]; then . /etc/profile; fi
                for _kade_init in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
                    if [ -f "$_kade_init" ] && [ -r "$_kade_init" ]; then break; fi
                done ;;
            *) _kade_init="$HOME/.bashrc" ;;
        esac ;;
    yash) _kade_init="$HOME/.yashrc" ;;
    *)
        unset ENV
        if [ "${KADE_SAVED_ENV+x}" ]; then
            export ENV="$KADE_SAVED_ENV"
            unset KADE_SAVED_ENV
        fi
        case "${SHELL##*/}" in
            mksh) _kade_init="${ENV-$HOME/.mkshrc}" ;;
            *ksh) _kade_init="${ENV-$HOME/.kshrc}" ;;
            *) _kade_init="${ENV-}" ;;
        esac ;;
esac
if [ -f "$_kade_init" ] && [ -r "$_kade_init" ]; then
    . "$_kade_init"
fi
unset _kade_init

set --
while IFS= read -r _kade_word; do
    set -- "$@" "$_kade_word"
done <<KADE_WORDS
$KADE_AGENT
KADE_WORDS
unset KADE_AGENT _kade_word
if cd "$1"; then
    shift
    command "$@" || :
fi
set --
