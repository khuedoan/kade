# Desktop interaction benchmarks

Run a real Kade window on GPUI's threaded, headless platform. A 240 Hz refresh gives
the foreground about 4.17 ms. These tests measure work per update and per session.
Use a physical display trace to measure when the user saw the result.

## Isolate terminal costs

Run these commands from the repository root.

| Command | Measurement |
| --- | --- |
| just bench-pty | On Unix, run the CLI helper with a real PTY. Time 32 attachments through the first decoded screen. Leave a second viewer unread and check 64 single-byte echoes, a 256 KiB paste and two 2 MiB output streams. The child checks the paste before it acknowledges receipt. |
| just bench-frames | Update one line or all 48 rows of a 160-column terminal. Build the frame and visit its spans while the previous frame remains live. This excludes PTY and GPU work. |
| just bench-attachment | Measure the time to attach a viewer to a simulated host. |

### PTY reader decision

Keep one reusable buffer per terminal. A second thread with four buffers did
not improve sustained output on an M1 Pro with macOS 26.7.3. The single
buffer also gave a shorter median echo time in 18 of 20 paired runs.

Both release builds used the same PTY benchmark, read size, polling policy
and parser. The second build passed filled buffers to the parser through a
bounded queue and recycled them through a second queue. After two warm-up
pairs, the benchmark alternated which build ran first. These are medians
across runs, including the median of each run's 95th percentile.

| Measurement | One buffer | Four buffers |
| --- | ---: | ---: |
| First screen | 113 µs | 116 µs |
| Echo | 49.8 µs | 54.3 µs |
| Echo, 95th percentile | 60.0 µs | 67.0 µs |
| Paste | 22.54 ms | 22.42 ms |
| NUL output | 11.07 ms | 11.13 ms |
| Printable output | 9.26 ms | 9.27 ms |

Repeat the comparison on the target system before adding a reader thread.

## Choose a workload

Choose one user action and a measurable result. Use an existing workload if it
exercises that path. Keep input generation and setup outside the timed region
unless they are part of the action. Measure a quiet window as well as sustained
changes, and include the cost of drawing intermediate states.

Report the cost per update and the distribution of slow frames. A headless frame
measures work in the application. For presentation on a physical display, use the
[macOS measurement](macos-measurement.md).

## Run

From the repository root, enter `nix develop .#test`. Use one benchmark process at a
time. Keep the same computer, power mode, renderer, compiler, and lockfile for both
revisions. A cold build can take longer than one run. Repeat the bounded build to
reuse its completed dependencies.

```sh
cargo test --locked -p kade-tests --example bench_features
cargo run --locked -p kade-tests --example bench_features -- benches
cd benches
cargo fmt --all --check
cargo clippy --locked --all-targets --no-deps -- -D warnings

timeout --kill-after=5s 290s cargo bench --locked --bench desktop --no-run
timeout --kill-after=5s 290s cargo bench --locked --bench desktop -- --test
timeout --kill-after=5s 290s cargo bench --locked --bench desktop -- --quick
```

For a comparison, keep the same benchmark sources and Cargo target directory.
Record the Git revision, hardware, power mode, display scale, refresh rate, test
arguments, renderer, and the reports from each run.
Run the baseline command on the original revision. Then run the comparison on
the changed revision. Use `Kade/session/DragDivider` or another full case name
after `--` to restrict both runs.

```sh
timeout --kill-after=5s 290s cargo bench --locked --bench desktop -- --save-baseline before
timeout --kill-after=5s 290s cargo bench --locked --bench desktop -- --baseline before
```

Compare wall time, instructions, IPC, allocations, GPU work, and frame budget
overruns. Include foreground context switches on Linux. Report unsupported counters
and missing GPU timings as unavailable. Use Criterion's raw samples and confidence
intervals. Test mode checks the workload once. Quick mode is a short trial.
Reserve speed comparisons for optimized, repeated measurements.

## What runs

Kade's `scene` feature uses the desktop's normal constructor, bundled fonts, icons,
layout engine, Ghostty emulator, and queues. It starts with default settings and
an in-memory local session. It replaces the PTY reader and writer at the event and
input boundaries. Each sample opens a 1320 × 840 window and fills the terminal
with 256 styled rows before timing. All keyboard and pointer input uses GPUI.

| Workload | Timed operation | Correctness check |
| --- | --- | --- |
| Typing | Alternate a character and Backspace with immediate PTY echo | One press and release in order, a new terminal frame, and the final prompt |
| Output | Send 1, 64, or 256 rows of styled terminal output | A fresh frame and every visible output row in order |
| Scroll | Alternate a three-line wheel movement and its reversal | A new frame and the expected scroll position |
| SplitZoom | Split on the best axis, zoom, then restore | New identity, horizontal split, visible panes, and final grids |
| SidebarFind | Toggle the sidebar, open Find, type, dismiss, then restore | Each query prefix, focus, and sidebar width |
| NarrowFind | Edit and correct a query in the fourth of four columns | Focus and the query after each edit |
| FloatDock | Float the active pane and dock it again | The same terminal identity and focus through both moves |
| DragDivider | Grab, move, reverse, and release the divider | Both live grid sizes, queued PTY resizes, and the release position |
| Overview16 update | Send one styled row to the inactive first tab while 16 previews are visible | A fresh background frame, ordered visible rows and unchanged focus |
| Overview16 session | Open a populated overview and choose the previous tab | Sixteen distinct terminals, tab index and identity |
| Live and Replay | Send 32 rows from a background task during Find input | All rows in order, final cursor, query changes, and replay acknowledgement |

Like [Zed’s editor benchmark](https://github.com/zed-industries/zed/blob/main/crates/benchmarks/benches/editor_render.rs),
single updates reuse a warm window. The fixture checks the viewport and rendered
primitives before timing, following [GPUI’s workspace benchmark](https://github.com/zed-industries/gpui/blob/main/crates/gpui_platform/benches/realistic_ui.rs).
Typing dispatches after GPUI releases the root
borrow in the same effect cycle, since key handling can synchronously redraw the
window. Each finite session gets its own window, with setup and teardown outside
timing. Input encoding, event delivery and intermediate checks count toward the
work. The stream tests submit more events than the bounded queue can hold and wait
for both the producer and the final frame. The renderer uses Metal on macOS or wgpu
on Linux when the platform supports it.

The package has its own workspace so Cargo cannot unify GPUI's test dispatcher with
the benchmark dispatcher. Its local lint settings mirror the root workspace.
Run the `bench_features` example before building. It checks the
locked graph, including development, build, and transitive dependencies.
