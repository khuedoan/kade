#!/usr/bin/env bash
set -euo pipefail

if [[ $(id -u) == 0 ]]; then
    [[ $PWD == /kade && -f /snapshot.tar ]]
    export NIX_CONFIG='experimental-features = nix-command flakes
max-jobs = 1
cores = 4'
    export NIX_DAEMON_SOCKET_PATH=/tmp/kade-nix.sock
    nix-daemon --daemon &
    chown -R nobody:nobody /kade
    chown nobody:nobody /cache
    exec nix develop .#containers --command bash -ec '
        exec setpriv --reuid=nobody --regid=nobody --clear-groups \
            env -i HOME=/cache USER=nobody LOGNAME=nobody SHELL=/bin/sh PATH="$PATH" LANG=C.UTF-8 \
            NIX_CONFIG="$NIX_CONFIG" NIX_REMOTE=daemon NIX_DAEMON_SOCKET_PATH="$NIX_DAEMON_SOCKET_PATH" \
            bash tests/container.sh "$@"
    ' kade "$@"
fi

export CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4
export KADE_NETWORK_VM=1
echo "Kade on $(uname -sm) as $(id -un)"
case "$1" in
    smoke)
        just cli
        nix develop .#test --command cargo exact \
            tabs::dragging_across_a_hidden_branch_keeps_the_visible_divider \
            -p kade-cli --test workspace --
        nix develop .#test --command cargo exact \
            desktop::accessibility::desktop_accessible_shortcuts \
            desktop::shortcuts::desktop_action_prompt_defaults \
            --workspace --test desktop-e2e -- --ignored --test-threads=1
        ;;
    model) just check-model ;;
    workspace) just test ;;
    desktop) just test-desktop ;;
    network) just test-network ;;
    nixos) just test-nixos ;;
    all) just test-e2e ;;
    *) exit 2 ;;
esac
