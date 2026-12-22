#!/bin/sh
set -eu
tool=${0%/*}
printf '%s\n' "$*" >> "$tool/log"
source=
for arg in "$@"; do
    case "$arg" in
        flake|eval|build) command="$arg" ;;
        git+*) source="$arg" ;;
    esac
done

case "$command" in
    flake)
        if test -f "$tool/offline"; then
            printf '%s\n' 'Fixture repository is offline' >&2
            exit 1
        fi
        if test -f "$tool/cached"; then
            printf '%s\n' 'warning: fixture fetch failed and Nix used cached data' >&2
        fi
        case "$source" in
            *ref=master|*ref=main|*rev=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)
                revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
                date=2
                ;;
            *ref=old)
                revision=dddddddddddddddddddddddddddddddddddddddd
                date=1
                ;;
            *ref=dev|*ref=next)
                revision=$(cat "$tool/channel")
                date=3
                ;;
            *)
                printf 'Unexpected flake reference %s\n' "$source" >&2
                exit 1
                ;;
        esac
        printf '{"revision":"%s","lastModified":%s}' "$revision" "$date"
        ;;
    eval)
        case "$source" in
            *rev=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\#packages.aarch64-linux.desktop.outPath|*rev=cccccccccccccccccccccccccccccccccccccccc\#packages.aarch64-linux.desktop.outPath)
                cat "$tool/next"
                ;;
            *) exit 1 ;;
        esac
        ;;
    build)
        if test -f "$tool/failed-build"; then
            printf '%s\n' 'Fixture build failed' >&2
            exit 1
        fi
        while test "$1" != --out-link; do shift; done
        case "$source" in
            '') ln -s "$3" "$2"; exit ;;
            *rev=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\#packages.aarch64-linux.desktop) ;;
            *) exit 1 ;;
        esac
        next=$(cat "$tool/next")
        mv "$tool/unbuilt" "$next"
        ln -s "$next" "$2"
        ;;
esac
