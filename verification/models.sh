#!/usr/bin/env bash
set -euo pipefail

mode=$1

system_model() (
    cd verification/system
    case "$1" in
        veil) lake build Protocol ;;
        model) lake build Model ;;
        system) lake build ;;
    esac
)

case "$mode" in
    system|veil|model) system_model "$mode"; exit ;;
    prove|replay) ;;
    *) exit 2 ;;
esac

if [[ $mode == prove ]]; then
    system_model system
    export LEAN_PATH="$(cd verification/system && lake env printenv LEAN_PATH)"
fi

tests=()
declare -A models=()

check_model() {
    local model=$1 crate=$2 fixture=$3 test=$4
    shift 4
    models[$model]=replay
    tests+=("$test")
    if [[ $mode == prove ]]; then
        local expected
        expected=$(lean -DwarningAsError=true --run "verification/$model.lean" "$@")
        printf '%s\n' "$expected" | diff -u "crates/$crate/tests/fixtures/$fixture.tsv" -
    fi
}

check_model Session server session blocks::terminal::simulation::lean_session_traces
check_model Focus desktop focus workspace::focus_history::lean_focus_history
check_model Catalog protocol catalog api::tests::lean_catalog_traces
check_model Close client close-order close::lean_close_order
check_model Demand client demand demand::lean_demand
check_model Service cli service blocks::lifetime::lean_service_lifetime
check_model Presence session presence block::tests::lean_terminal_presence
check_model Catalog desktop catalog-edits workspace::catalog::tests::lean_catalog_disconnects edits
check_model Catalog client snapshot-order host::tests::lean_snapshot_order snapshots
check_model Catalog client move-receipts workspace::movement::tests::lean_move_receipts moves
check_model Catalog client move-admission movement::lean_move_admission move-admission
check_model Catalog desktop pane-owners workspace::catalog::tests::lean_pane_owners owners
check_model Catalog desktop opening-sessions workspace::catalog::tests::lean_opening_sessions scope

check_model Indexes desktop cycle cycle::tests::lean_navigation_cycle cycle
check_model Indexes desktop overview-grid tabs::overview::grid::tests::lean_overview_navigation grid
check_model Indexes protocol names api::tests::lean_automatic_names
check_model Indexes cli choice-indexes cli::lua::tests::lean_choice_indexes choices
check_model Indexes config picker lua::action::tests::lean_picker_selections selection

if [[ $mode == prove ]]; then
    (
        cd verification/system
        lake env lean -DwarningAsError=true --run Tests/Admission.lean |
            diff -u ../../crates/server/tests/fixtures/admission.txt -
        lake env lean -DwarningAsError=true --run Tests/Worker.lean |
            diff -u ../../crates/server/tests/fixtures/worker.txt -
        lake env lean -DwarningAsError=true --run Tests/Submission.lean |
            diff -u ../../crates/client/tests/fixtures/submission.txt -
        lake env lean -DwarningAsError=true --run Tests/Approval.lean |
            diff -u ../../crates/server/tests/fixtures/approval.txt -
        lake env lean -DwarningAsError=true --run Tests/Reader.lean refill |
            diff -u ../../crates/server/tests/fixtures/refill.txt -
        lake env lean -DwarningAsError=true --run Tests/Reader.lean |
            diff -u ../../crates/server/tests/fixtures/reader.txt -
        lake env lean -DwarningAsError=true --run Tests/Flow.lean |
            diff -u ../../crates/server/tests/fixtures/service-order.txt -
        lake env lean -DwarningAsError=true --run Tests/Frames.lean |
            diff -u ../../crates/terminal/tests/fixtures/frames.txt -
        lake env lean -DwarningAsError=true --run Tests/Replay.lean |
            diff -u ../../crates/server/tests/fixtures/attachment-replay.txt -
        lake env lean -DwarningAsError=true --run Tests/Replay.lean live |
            diff -u ../../crates/server/tests/fixtures/live-stream.tsv -
    )
fi
tests+=(blocks::terminal::reader::lean_refills terminal::tests::lean_queued_submission blocks::terminal::simulation::admission::lean_paste_approval blocks::terminal::reader::lean_read_gaps blocks::terminal::simulation::admission::lean_input_admission blocks::terminal::simulation::rig::lean_worker_traces blocks::terminal::inbox::tests::lean_service_order tests::synchronized_output_matches_lean blocks::terminal::block::tests::lean_output_deadlines blocks::terminal::simulation::lean_live_stream blocks::terminal::simulation::attachment::lean_attachment_replay)
check_model Attachment desktop attachment session::tests::attachment::lean_reconnect_traces
check_model Attachment client undo-screens terminal::screen::tests::lean_undo_screens reveal
check_model Attachment client bindings terminal::tests::lean_recovery_bindings binding
check_model Attachment client launch-recovery dispatch::lean_launch_recovery launch
check_model History desktop history session::tests::attachment::lean_history_traces
check_model History terminal scroll tests::lean_scroll_traces scroll
check_model History terminal pixels scrollback::tests::lean_pixel_scroll pixels
check_model History terminal find find::tests::lean_find_steps find

check_model Keyboard desktop writes session::tests::attachment::lean_write_traces writes
check_model FrameWriter protocol frame-writer frame::tests::lean_frame_writes
check_model Keyboard desktop keyboard workspace::terminal_input::tests::lean_keyboard_traces
check_model Keyboard desktop releases window::input::tests::lean_key_releases releases
check_model Keyboard terminal modifiers input::tests::lean_modifier_encodings modifiers
check_model Keyboard terminal symbols input::tests::lean_named_symbols symbols
check_model Shortcuts config shortcuts shortcuts::tests::lean_shortcut_modes
check_model Subscription client client-control control::tests::lean_queued_requests
check_model Paste desktop paste window::input::pending::tests::lean_paste_traces

check_model Split desktop split workspace::split_resize::tests::lean_split_positions
check_model Split desktop floating-edges workspace::drag::tests::lean_floating_edges floating
check_model Redraw desktop redraw workspace::grid::transition::tests::lean_layout_frames
check_model Placement session placement layout::placement::tests::lean_placements
check_model Placement desktop blocks workspace::tests::lean_block_layout blocks

check_model Viewport client viewport terminal::viewer::input::tests::lean_viewport_traces
check_model Viewport desktop control-requests session::tests::attachment::control::lean_control_requests requests
check_model Viewport terminal cells cell_size::tests::lean_snapshot_cells cells
check_model Cursor terminal cursor tests::cursor::lean_cursor_restore
check_model Position terminal position tests::cursor::lean_cursor_reports

check_model Preedit desktop preedit blocks::terminal::ime::tests::lean_preedit_ranges
check_model Preedit desktop preedit-privacy blocks::terminal::ime::tests::lean_preedit_privacy privacy
check_model Glyphs desktop glyphs components::paint::grid::tests::lean_glyph_positions
check_model PaneBackground desktop pane-backgrounds components::chrome::tests::lean_pane_backgrounds

check_model Retention server scrollback blocks::terminal::scrollback::tests::lean_restore_text
check_model Retention server replay blocks::terminal::resume::tests::lean_replay_windows replay
check_model Flow server flow blocks::terminal::inbox::tests::lean_flow_traces
check_model Flow desktop event-budget window::events::tests::lean_event_budgets desktop
check_model Replies server replies blocks::terminal::simulation::replies::lean_reply_traces
check_model FocusReport server focus-reports blocks::terminal::simulation::replies::lean_focus_reports
check_model Chunks cli chunks chunks::lean_chunk_traces
check_model Graphics server graphics blocks::terminal::stream::tests::lean_graphics_traces

check_model Agent server agent programs::agent::tests::lean_agent_traces
check_model Restart cli restart recovery::lean_restart_records
check_model Restart cli restart-crash recovery::lean_restart_after_crash crash

check_model Forward transport forward lean_socket_cleanup
check_model Pairing server pairing publisher::access::tests::lean_pairing_traces
check_model Transfer client transfer files::tests::lean_transfer_lengths
check_model Transfer server transfer-cancellation publisher::tests::files::lean_transfer_cancellation cancel

check_model Compatibility cli compatibility compatibility_matches_lean
check_model Compatibility desktop undo-replies session::tests::lean_undo_replies undo
check_model Compatibility desktop close session::tests::close_matches_lean close

check_model Completion server completion blocks::terminal::simulation::rig::lean_completion_traces
check_model Completion server hold blocks::terminal::simulation::rig::lean_hold_traces hold
check_model Recovery server recovery programs::rules::tests::lean_recovery_traces
check_model Recovery cli workspace-recovery recovery::lean_workspace_recovery_preserves_the_last_layout workspace
check_model Directories server directories persistence::checkpoints::tests::lean_directory_changes
check_model Recovery client desktop-recovery hub::checkpoint::tests::lean_desktop_recovery desktop
check_model Recovery client checkpoint-selection hub::checkpoint::tests::lean_checkpoint_selection selection

check_model TabIdentity cli tab-identity tabs::host_catalog_matches_lean_tab_traces
check_model TabIdentity cli tab-reservations reservations::hidden_tab_reservations_match_lean reservations
check_model Selection server active-window session::focus::lean_active_window recent
check_model Selection cli tab-selection tab_selection::lean_selection_traces
check_model Selection cli pane-selection tab_selection::lean_pane_selection panes
check_model Selection desktop picker actions::palette::search_tests::lean_picker_traces picker
check_model Selection desktop overview-focus tabs::overview::grid::tests::lean_overview_focus overview
check_model Selection desktop overview-drag tabs::overview::actions::tests::lean_overview_drag drag
check_model Selection desktop saved-hosts hosts::saved::tests::lean_saved_host_refreshes hosts
check_model SessionEdit cli session-edit tab_selection::lean_session_edits_publish_only_after_storage_succeeds

check_model Preview preview preview navigation_matches_lean_traces
check_model Playback desktop playback blocks::preview::animation::lean_animation_frames

for source in verification/*.lean; do
    model=${source##*/}
    if [[ ! -v "models[${model%.lean}]" ]]; then
        echo "Missing model check for $source" >&2
        exit 1
    fi
done

case $mode in
    prove) ;;
    replay) cargo exact "${tests[@]}" --workspace --tests -- ;;
    *) exit 2 ;;
esac
