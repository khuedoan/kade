#!/bin/sh

IFS= read -r request || :
directory=${0%/*}
printf '%s\n' "$$" > "$directory/provider-pid"

case "$request" in
    '{"version":1,"method":"check","args":{"count":-7,"enabled":true,"text":"a; $(echo test)"}}')
        test -z "${KADE_PROVIDER_TEST_SECRET+x}" || exit 21
        printf '%s\n' '{"version":1,"result":{"accepted":true,"count":-7,"text":"a; $(echo test)"}}'
        ;;
    *'"method":"bad-type"'*)
        printf '%s\n' '{"version":1,"result":{"accepted":"true"}}'
        ;;
    *'"method":"emit"'*)
        printf '%s\n' '{"version":1,"result":{"accepted":true},"events":[{"name":"updated","payload":{"count":-7}}]}'
        ;;
    *'"method":"bad-event-fields"'*)
        printf '%s\n' '{"version":1,"result":{"accepted":true},"events":[{"name":"updated","payload":{"count":-7}},{"name":"updated","payload":{"count":"wrong"}}]}'
        ;;
    *'"method":"bad-event-name"'*)
        printf '%s\n' '{"version":1,"result":{"accepted":true},"events":[{"name":"undeclared","payload":{}}]}'
        ;;
    *'"method":"bad-event-count"'*)
        printf '%s' '{"version":1,"result":{"accepted":true},"events":['
        for n in 1 2 3 4 5 6 7 8; do
            printf '%s' '{"name":"updated","payload":{"count":-7}},'
        done
        printf '%s\n' '{"name":"updated","payload":{"count":-7}}]}'
        ;;
    *'"method":"bad-version"'*)
        printf '%s\n' '{"version":2,"result":{"accepted":true}}'
        ;;
    *'"method":"duplicate"'*)
        printf '%s\n' '{"version":1,"result":{"accepted":false,"accepted":true}}'
        ;;
    *'"method":"bad-json"'*)
        printf '%s\n' 'missing JSON'
        ;;
    *'"method":"failure"'*)
        printf '%s\n' '{"version":1,"result":{"accepted":true}}'
        exit 22
        ;;
    *'"method":"large"'*)
        while :; do printf '%01024d' 0; done
        ;;
    *'"method":"descendant"'*)
        (exec 1>&-; while :; do :; done) &
        printf '%s\n' "$!" > "$directory/descendant-pid"
        printf '%s\n' '{"version":1,"result":{"accepted":true}}'
        ;;
    *'"method":"hang"'*)
        exec 1>&-
        while :; do :; done
        ;;
    *) exit 23 ;;
esac
