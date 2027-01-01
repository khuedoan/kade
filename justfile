all: desktop

desktop:
    nix develop .#desktop --command cargo build --locked --workspace

[macos]
mac:
    nix develop .#desktop --command cargo build --locked --release \
        --package kade-desktop --bin kade-desktop --package kade-cli --bin kade --target-dir "${CARGO_TARGET_DIR:-target}"
    bash crates/desktop/bundle-mac.sh "${CARGO_TARGET_DIR:-target}/release"

[macos]
mac-dmg: mac
    bash crates/desktop/dmg-mac.sh "${CARGO_TARGET_DIR:-target}/release"

cli:
    nix develop .#cli --command cargo build --locked --package kade-cli

docs:
    nix develop .#tools --command mdbook build docs

api-reference:
    nix develop .#test --command env KADE_UPDATE_API=1 cargo test --locked -p kade-cli --test schema operation_list -- --exact

docs-serve:
    nix develop .#tools --command mdbook serve docs

test:
    nix develop .#test --command cargo test --locked --workspace

fmt:
    nix develop .#test --command cargo fmt-kade
    nix develop .#test --command cargo fmt --manifest-path benches/Cargo.toml --all
    nix develop .#test --command cargo fmt --manifest-path verification/fuzz/Cargo.toml
    nix develop .#tools --command find flake.nix nix -type f -name '*.nix' -exec nixfmt {} +

clippy-strict:
    nix develop .#test --command cargo lint

[private]
check-nix:
    nix develop .#tools --command find flake.nix nix -type f -name '*.nix' -exec nixfmt --check {} +
    nix develop .#tools --command statix check flake.nix
    nix develop .#tools --command statix check nix
    nix develop .#tools --command deadnix --fail flake.nix nix
    nix build ".#checks.$(nix eval --impure --raw --expr builtins.currentSystem).architecture" --no-link

[linux]
check-display:
    nix develop .#test --command cargo exact \
        linux::wayland::window::presentation_state_tests::failure_tracks_whether_the_surface_has_presented \
        linux::wayland::window::presentation_state_tests::only_retry_states_require_presentation \
        --lib -p kade-desktop -p gpui_platform_linux \
        --features kade-desktop/visual-tests,kade-desktop/frame-trace -- --test-threads=1

[macos]
check-display: cli
    nix develop .#test --command cargo exact \
        display::tests::adaptive_display_reports_its_fastest_interval_even_with_a_zero_mode \
        display::tests::no_primary_screen_during_display_loss \
        display::tests::selected_fixed_mode_retains_fractional_rates \
        window::display_recovery::tests::a_reparented_view_requires_a_live_owner_and_a_fresh_link \
        window::display_recovery::tests::scale_mode_and_wake_notifications_use_the_final_display \
        window::display_recovery::tests::wake_without_a_screen_waits_for_reconnection \
        window::tests::display_backing_scale_tracks_the_window_without_a_screen \
        window::tests::display_id_for_screen_handles_missing_metadata \
        --lib -p kade-desktop -p gpui_platform_macos \
        --features kade-desktop/visual-tests,kade-desktop/frame-trace -- --test-threads=1
    nix develop .#test --command cargo test --locked -p kade-desktop --features frame-trace --test macos
    nix develop .#test --command cargo test --locked -p kade-desktop --features visual-tests --test physical_shortcuts

[macos]
check-metal:
    nix develop .#test --command cargo exact \
        drawable_request::tests::drawable_lifecycle \
        drawable_request::tests::rebind_waits_for_old_metal_call_without_claiming_its_result \
        drawable_request::tests::request_only_when_the_scene_needs_a_drawable \
        --lib -p kade-desktop -p gpui_platform_macos \
        --features kade-desktop/visual-tests,kade-desktop/frame-trace -- --test-threads=1

check-interactions: check-display
    nix develop .#test --command cargo test --locked -p kade-desktop --lib --bins --test interactions --features visual-tests
    nix develop .#test --command cargo fmt --manifest-path benches/Cargo.toml --all --check
    nix develop .#test --command python3 -B crates/desktop/tests/desktop-e2e/desktop/test_soak.py
    nix develop .#test --command cargo test --locked -p kade-desktop --test rendered_frames
    nix develop .#test --command python3 -B -m unittest discover -s benches
    nix develop .#test --command python3 -B benches/macos/test_report.py
    nix develop .#test --command cargo run --locked -q -p kade-tests --example bench_features -- benches

test-frames:
    nix develop .#test --command cargo exact rendered_frames -p kade-desktop --test rendered_frames -- --ignored --nocapture

[unix]
bench-pty:
    nix develop .#test --command cargo bench --locked -p kade-cli --bench pty

bench-frames:
    nix develop .#test --command cargo bench --locked -p kade-terminal --bench frames

bench-attachment:
    nix develop .#test --command cargo exact blocks::terminal::simulation::benchmark::attachment_latency --release -p kade-server --lib -- --ignored --nocapture

test-release:
    nix develop .#test --command bash crates/release/check-desktop.sh

test-render-bench:
    nix develop .#test --command cargo bench --locked --manifest-path benches/Cargo.toml --bench desktop -- --test

check: check-nix check-interactions
    nix develop .#test --command cargo fmt-kade --check
    nix develop .#test --command cargo fmt --manifest-path verification/fuzz/Cargo.toml --check
    nix develop .#test --command cargo check --locked --manifest-path verification/fuzz/Cargo.toml --bin protocol
    nix develop .#test --command cargo test --locked -p kade-tests --test architecture --example source_inventory --example exact --example bench_features
    nix develop .#test --command cargo machete
    nix develop .#test --command cargo lint

coverage:
    nix develop .#coverage --command bash tests/coverage.sh

test-host:
    nix develop .#cli --command cargo test --locked --package kade-server --package kade-cli

test-desktop: cli
    nix develop .#test --command cargo exact desktop

[linux]
test-window: cli
    nix develop .#test --command cargo exact desktop::window::desktop_window_runs_a_local_command -p kade-desktop --features frame-trace --test desktop-e2e -- --ignored --nocapture

[macos]
test-window: cli check-metal
    nix develop .#test --command cargo exact window::desktop_window_runs_a_local_command window::deferred_final_frame_reaches_the_screen_without_input window::prefetched_final_frame_reaches_the_screen_without_input -p kade-desktop --features frame-trace --test macos -- --ignored --test-threads=1 --nocapture

[macos]
[positional-arguments]
measure-metal output *options:
    nix develop .#test --command python3 -B benches/macos/measure.py --output "$@"

measure-frame-latency samples="6":
    KADE_FRAME_SAMPLES={{quote(samples)}} nix develop .#test --command sh -eu -c '\
        features=$(cargo tree --locked -p kade-desktop --features frame-trace -e normal,build,dev,features); \
        if printf "%s\n" "$features" | grep -F "feature \"test-support\""; then exit 1; fi; \
        cargo build --locked --release -p kade-cli --bin kade; \
        cargo exact frame_latency --config "target.\"cfg(unix)\".runner = [\"timeout\", \"5m\"]" \
            --release -p kade-desktop --features frame-trace --test desktop-e2e -- --ignored --nocapture'

test-agents claude="claude" pi="pi":
    nix develop .#test --command env KADE_TEST_CLAUDE={{quote(claude)}} KADE_TEST_PI={{quote(pi)}} cargo exact agents::real::offline_conversations --config 'target."cfg(target_os = \"linux\")".runner = ["unshare", "--user", "--map-current-user", "--keep-caps", "--net"]' -p kade-cli --test workspace -- --ignored --nocapture

test-soak seconds="0": cli
    nix develop .#test --command env KADE_SOAK_SECONDS={{quote(seconds)}} cargo exact network desktop::soak::iroh_soak

test-mesh option="": cli
    case {{quote(option)}} in '') scenario=iroh_mesh;; --delayed-terminal) scenario=iroh_delayed;; *) exit 2;; esac; \
        nix develop .#test --command cargo exact network "$scenario"

simulate cases="256" seed="1262568517":
    nix develop .#test --command env PROPTEST_CASES={{quote(cases)}} PROPTEST_RNG_SEED={{quote(seed)}} cargo exact blocks::terminal::simulation::timeline::scheduled_sessions -p kade-server --lib --

replay-session trace="target/session-failure.json":
    nix develop .#test --command env KADE_SIM_TRACE="$(realpath {{quote(trace)}})" cargo exact blocks::terminal::simulation::timeline::scheduled_sessions -p kade-server --lib --

verify: check-model

verify-system:
    nix develop .#formal --command bash verification/models.sh system

verify-veil:
    nix develop .#formal --command bash verification/models.sh veil

verify-model:
    nix develop .#formal --command bash verification/models.sh model

prove-models:
    nix develop .#formal --command bash verification/models.sh prove

verify-verus:
    nix develop .#verus --command cargo verus verify --locked -p kade-session

check-model: verify-verus prove-models
    nix develop .#test --command bash verification/models.sh replay

test-processes:
    nix develop .#test --command cargo test --locked -p kade-cli -p kade-desktop --test commands --test skill --test workspace --test reattach --test config --test pairing --test compatibility -- --test-threads=3

fuzz-protocol seconds="60":
    nix develop .#fuzz --command cargo fuzz run --fuzz-dir verification/fuzz protocol -- -max_len=65575 -max_total_time={{quote(seconds)}}

mutate-tab-admission output:
    nix develop .#test --command cargo mutants --file crates/server/src/session/window_registry.rs --test-package kade-cli --no-shuffle --output {{quote(output)}} -- --test workspace

test-nixos:
    system=$(nix eval --impure --raw --expr builtins.currentSystem); nix build ".#checks.$system.workspace" ".#checks.$system.accounts" ".#checks.$system.distributed" --max-jobs 1 --no-link --print-build-logs

test-network:
    just {{if env("KADE_NETWORK_VM", "") == "1" { "test-network-vm" } else { "test-network-native" }}}

[private]
test-network-native: cli
    nix develop .#test --command cargo exact network

test-network-vm:
    nix develop .#test --command cargo build --locked -p kade-transport --example test_relay
    nix develop .#test --command bash nix/vm-tests/network.sh

test-portable suite="all":
    nix develop .#containers --command cargo run --locked -p kade-tests --features docker --example container -- {{quote(suite)}}

test-e2e: check-model test test-desktop test-network test-nixos

[macos]
ios device="":
    bash crates/mobile/ios/run.sh {{quote(device)}}

android:
    nix develop .#android --command bash crates/mobile/android/build.sh
