# Verification

Run `nix develop .#tools --command just test-portable` to [test with Docker](#test-with-docker). The suite checks Verus and the Lean models, runs the Rust workspace and host compatibility tests, drives the Linux desktop, and tests connections across network namespaces and NixOS virtual machines.

On Linux, run `nix develop .#tools --command just test-e2e` to use the local system. The network tests need unprivileged user namespaces, virtual Ethernet pairs, and Linux network emulation. The VM tests use KVM when it is available.

| Check | Command | What the check covers |
| --- | --- | --- |
| Source and dependency rules | `nix develop .#tools --command just check` | Check formatting, dependencies and crate boundaries. Run Clippy and build the protocol test target in `verification/fuzz`. |
| Rust style | `nix develop .#tools --command just clippy-strict` | Run the Clippy step of `just check` on all targets and features. |
| Host and client behavior | `nix develop .#tools --command just test test-desktop` | The Rust suite includes the Linux host regressions. The desktop test checks input and layout in the live client. Use `just test-host` to run only the Rust host tests. |
| [Native window](#test-a-native-window) | `nix develop .#tools --command just test-window` | Check a local terminal and frame submission on Linux or Apple silicon. |
| [Line coverage](#line-coverage) | `nix develop .#tools --command just coverage` | Measure the CLI and desktop on Linux. Read the Wayland, network, and combined reports. |
| Process integration | `nix develop .#tools --command just test-processes` | Run the host, CLI, Lua scripts, agent hooks, pairing, desktop helper, configuration inspection, and tab trace replay. |
| Packaged applications | `nix develop .#tools --command just test-nixos` | Three NixOS tests exercise local sockets, separate Linux accounts, and two desktops connected to two Iroh hosts. |
| Network conditions | `nix develop .#tools --command just test-network` | Direct Iroh, a forced relay, an extra 150 ms of delay in each direction, and one handoff and outage cycle. |
| Extended handoff | `nix develop .#tools --command just test-soak 28800` | Repeat the handoff and recovery test for eight hours. Kade finishes the last cycle before it stops. |
| Installed agents | `nix develop .#tools --command just test-agents /path/to/claude /path/to/pi` | Start both real agents offline with synthetic conversations. This optional check requires both executables. |
| Session grid, cursor and Undo | `nix develop .#tools --command just verify-verus` | Verus checks the Rust constructors and the tab reservation rule for Undo. A grid has 1 to 180,000 cells. Each pixel dimension fits in a PTY size field. Advancing a cursor preserves its stream and cannot wrap. Replay distance requires the same stream and a nonnegative difference that fits in memory indexing. |
| Verus and Lean models | `nix develop .#tools --command just check-model` | Check pane control, tab identity, preview navigation, pairing, compatibility, restart, and process completion. Compare the generated traces with the fixtures and replay them against Rust. |
| Session simulation | `nix develop .#tools --command just simulate` | Schedule four clients on two panes. Delay messages, interrupt connections, and restart hosts. |
| Protocol fuzzing | `nix develop .#tools --command just fuzz-protocol 60` | libFuzzer drives frame, snapshot, resume, workspace command, and catalog decoding on x86-64 Linux. Each accepted snapshot must survive the wire decoder byte for byte. Cursor preferences must come from the first screen. |
| Mutation check | `nix develop .#tools --command just mutate-tab-admission /tmp/kade-mutants` | Cargo Mutants changes tab lookup and reservation handling in temporary copies and runs the host tests against each change. |

See [formal checks and protocol tests](models.md), [Linux desktop and VM tests](linux-tests.md) and [session simulation](simulation.md) for the scenarios and their limits.

## Test upload recovery on macOS

Run the following test on a Mac with `hdiutil`. The test mounts private exFAT,
FAT32, APFS, and HFS+ disk images. It stops the publisher during a batch and
restarts it without the original write grant. The destination must contain
only the original entries after the restart.

```sh
nix develop .#test --command cargo test --locked -p kade-cli --test pairing restart_removes_interrupted_uploads_on_macos_volumes -- --ignored
```

## Compare workspace behavior

On a Unix host with Rex installed, set `KADE_REFERENCE_CLI` to the path of its CLI. For the macOS app, run the following command from the repository root.

```sh
export KADE_REFERENCE_CLI='/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex'
nix develop .#test --command cargo test --locked -p kade-cli --test workspace reference:: -- --ignored
```

Each test starts both servers in private directories. It checks the reference
server's process ID before it creates a session. The tests compare active
windows, focused blocks, layout order and detached blocks after each change.

- Step through panes and windows with and without wrapping.
- Move a live block to each side of an anchor and compare the split sizes.
- Track window and block IDs through moves, Undo and restart. Exit a shell
  and open another window.

## Terminal attachment benchmark

Run `nix develop .#tools --command just bench-attachment` for a release build.
The benchmark reports the median and 95th percentile for snapshot capture and encoding, client restore, and time through the first emulator frame. It includes all history pages. It excludes socket transport and GPU presentation.
The second set measures delivery to a fast viewer with and without a stalled viewer. The PTY filter splits each output burst into frames before timing starts. Each sample includes all frames in the burst. The test replaces each evicted viewer outside the timed interval and checks that the fast viewer receives every byte.

## Test with Docker

Use a full Git checkout, Nix with flakes, and a running Docker engine for Linux containers. The launcher uses the engine's Linux architecture, either x86-64 or ARM64. On an Apple silicon Mac, start Docker Desktop. Run these commands at the repository root.

```sh
# Run one host test and two live desktop tests.
nix develop .#tools --command just test-portable smoke
# Run the complete Linux end-to-end suite.
nix develop .#tools --command just test-portable
```

To run one part of the suite, replace `smoke` with `model`, `workspace`, `desktop`, `network`, or `nixos`. A failed test returns a nonzero exit code.

The [Testcontainers launcher](https://github.com/khuedoan/kade/blob/master/tests/examples/container.rs) sends the working copies of tracked test and build inputs to a pinned Nix image. Use `git add -N` for new source files before you test. The container gets no checkout mount or Docker socket. The first run downloads the toolchains and builds dependencies.

Docker keeps the Nix store and Cargo files in the volumes `kade-tests-nix-c6d705b3` and `kade-tests-cargo-v1`. Each run uses the container name `kade-tests` so that only one suite can write to these volumes at a time. If Docker reports a name conflict, check `docker ps -a --filter name=kade-tests`. Wait for an active run to finish. If an interrupted run left an exited container, use `docker rm kade-tests` to remove it.

On an x86-64 Linux host, the Nix and Cargo volumes used about 23 GiB in total after the first builds. Allow more space for temporary files, later builds and the Docker disk image. The four-machine test starts two graphical guests with 2304 MiB each and two host guests. The network guest uses 4096 MiB. On Docker Desktop, allow additional memory for Linux and QEMU.

The Linux desktop uses a private Sway display and software Vulkan. The portable network suite starts a Linux VM because Docker can block the creation of network namespaces. The tests add packet delay and block direct UDP traffic to exercise relay connections. See the [plan for reducing VM tests](workspace-plan.md#reduce-the-nixos-vm-tests). QEMU uses software emulation when KVM is unavailable. Allow extra time for the network and NixOS tests.

This run covers the Linux builds. Use a native macOS build to check Metal, keyboard shortcuts, and window behavior on a Mac. GPU timing, the long soak, real agent programs, fuzzing and coverage have separate commands.

## Test a native window

Run `nix develop .#tools --command just test-window` from a full checkout. On a Mac, use a graphical login and Xcode with the Metal toolchain. The test opens a visible Kade window. On Linux, it uses a private Wayland display.

The [window test](https://github.com/khuedoan/kade/blob/master/crates/desktop/tests/desktop-e2e/desktop/window.rs) gives Kade a temporary home. A command starts in a directory with a space in its name. The test waits for a frame, checks the grid size against `stty size`, and checks the cursor position after a wide character and a combining mark. It requires a second frame and a clean exit. On macOS, the test checks that the app stays open after the last window closes. It then sends Quit to the test app. A frame submission does not establish when a physical display showed the text.

The regular Linux desktop suite runs the same command and checks the output color in the captured window. Run `test-window` separately to check the frame trace.

## Source boundaries

Run `nix develop .#tools --command just fmt` to format Rust and the Nix expressions
in `flake.nix` and `nix/`. Run `nix develop .#tools --command just check` to
verify the result. The pinned Nix tools are nixfmt, statix and deadnix. Cargo
Machete checks for unused dependencies. The compiler enforces field privacy.

The Nix check reads manifests, target and build tables, workspace lints and
resolved direct versions. The [architecture test](https://github.com/khuedoan/kade/tree/master/tests/architecture)
uses Cargo's package identities, including renamed, development and platform
dependencies. It checks the Rust source of each member before target filtering.
It reports private file-wide glob imports outside preludes and direct references
to GPUI or `Desktop` in the listed decision modules. The syntax check has no
macro expansion or cross-file type resolution. Inspect indirect aliases and
generated code during [review](code-style.md#independent-review).

Run the focused checks with
`nix develop .#test --command cargo test --locked -p kade-tests --test architecture`.
The only package exception permits the desktop tests to use real Ghostty
snapshot bytes. It applies to the unrenamed, target-independent development
dependency. Remove the exception when the last consumer goes away. The tests
reject a replacement with the same count, a stale exception and a reintroduction.

### What CI requires

The Desktop workflow runs on pushes and pull requests. Linux and macOS run
workspace tests. Linux runs `just check` and builds the book. macOS runs
`just clippy-strict`. The **Kade verification** job requires the platform matrix,
Linux package checks, and Linux rendering benchmarks to pass.

To block a merge, a branch rule must require **Kade verification**. The workflow
alone cannot block a Git push. Keep direct pushes to `master` available.

## Rust style

Run `just fmt` in the Nix tools shell to apply the formatting rules in the [Rust style guide](https://github.com/google/styleguide/blob/eba064479e0ad1970746251e118d10f4dbf16895/rustguide.md). It groups imports by module, formats macro matchers and uses lowercase hexadecimal literals. Use `cargo fmt-kade` directly in the Rust development shell.

`cargo lint` runs Clippy on all workspace targets and features for the current platform. Warnings fail the check. Linux CI runs it through `just check`. The macOS job uses `just clippy-strict`. Each workspace crate must inherit the [workspace lints](https://github.com/khuedoan/kade/blob/master/Cargo.toml) with `[lints]` and `workspace = true`. The architecture check verifies this setting.

- Use one version of each direct dependency across the workspace. The architecture check reads the resolved versions in `Cargo.lock`, including build, test and target dependencies. Clippy rejects new duplicate dependencies. The list in `clippy.toml` covers packages whose transitive users need incompatible versions.
- Keep control flow simple. The workspace rejects a Clippy cognitive complexity score above 25 for a function, including tests. Split a large operation at a boundary such as request decoding or reply validation.
- Use pattern matching or `?` for recoverable errors. Use `expect` to explain an invariant. Tests can use `unwrap`.
- Handle values marked `#[must_use]`. The workspace rejects `let _ =` on these values. Match the result at the call site. For example, a stream can already be closed when a reset arrives. An optional interaction report can encounter a full or disconnected queue.
- Import types and qualify function calls with the module name. Import a trait as `_` when you need only its methods.
- Import enum variants with `*` only inside a function that works mainly with that enum. Put a checked exception on the import. Clippy skips this rule when it compiles a test harness, so use `cfg_attr(not(test), expect(...))`.
- Borrow data when possible. Use `clone_from` or `clone_into` to reuse a destination buffer when a copy is necessary.
- Check numeric bounds before conversion. Use `From` for lossless conversions and `TryFrom` when a value can be out of range. State the rounding or saturation rule where a cast is necessary.
- Use `Arc::clone` or `Rc::clone` to make shared ownership explicit. Mark a return value with `#[must_use]` if the caller needs it for correct operation.
- Give assertions in application code a message that helps diagnose a failure. Keep test assertions concise when the condition explains the failure.
- Do not catch panics or access a poisoned lock. The [Clippy configuration](https://github.com/khuedoan/kade/blob/master/clippy.toml) lists the prohibited methods.
- Use safe Rust. If an operating system interface requires unsafe code, limit the exception to the operation. Explain why the exception is necessary in `#[expect(unsafe_code, reason = "...")]`. Add a separate `SAFETY:` comment that explains why the operation is sound.

The [workspace rules](https://github.com/khuedoan/kade/blob/master/Cargo.toml) require documentation for public APIs and deny Clippy's default, Cargo, nursery and pedantic groups. Run `just clippy-strict` in the tools shell or [`cargo clippy-strict`](https://github.com/khuedoan/kade/blob/master/.cargo/config.toml) in the Rust shell. Both use the same rules as `cargo lint`.

Keep the smallest scope that callers need. Rust's `unreachable_pub` rejects a public item in a private module. Clippy's `redundant_pub_crate` can reject both `pub(crate)` and `pub(super)` in the same module. The workspace keeps the Rust check and excludes this one nursery rule.

During code review, check module boundaries, API names and the need for shared ownership. Clippy cannot decide which design best fits the application.

## Line coverage

The [coverage runner](https://github.com/khuedoan/kade/blob/master/tests/coverage.sh) instruments a separate Cargo build. It runs the Rust workspace tests, the [Wayland tests](https://github.com/khuedoan/kade/blob/master/tests/examples/exact.rs), and the [isolated network tests](https://github.com/khuedoan/kade/blob/master/tests/network-cases). The network tests need Linux user and network namespaces. LLVM saves counters while each program runs, including programs that the tests stop.

Each run creates a directory under `target/coverage`. The runner records the hashes of the desktop, host, and peer binaries in `binaries.sha256`. It checks the hashes after each end-to-end suite. A changed binary stops the run before LLVM combines the counters.

| Report | Tests that contribute counters |
| --- | --- |
| `desktop.txt` | Wayland |
| `network.txt` | Iroh mesh, delayed terminal, and one handoff and recovery round |
| `combined.txt` | Rust workspace, Wayland, and network |

The reports count mapped lines under `crates/` in both application binaries. They exclude test files, build scripts, and simulation code. The NixOS guests and installed agents run separately. Record the revision, toolchain, and test counts with each report.

## macOS terminal performance

This test compares Kade and Ghostty on a Mac with an M1 Pro, 32 GB of memory and macOS 26.7.3. It ran on 16 December 2026. It used Kade `df66643` with the pane and Metal queue changes, and Ghostty 1.4.0.

Each app received the same input on a 122 × 46 grid. Each run used two seconds of input and 320 ms for pending work. Cursor replies measure how quickly the terminal processes input. They exclude display delay. CPU time includes the app, its host and any relay. It excludes the input generator. GPU time uses the change in the window process's Metal `accumulatedGPUTime` counter.

Each value is the median of four runs, followed by the range. Lower is better. Bold marks the lowest median. A diamond means that the two ranges overlap.

| Median reply (ms) | Kade | Ghostty |
| --- | ---: | ---: |
| Sparse pane, 120 edits/s | **0.177** (0.160–0.190) | 0.413 (0.280–0.624) |
| Full pane, 120 edits/s | **0.123** (0.104–0.161) | 0.474 (0.302–0.685) |
| Full redraw, 60 redraws/s | **0.285** (0.262–0.332) | 1.214 (0.770–2.108) |
| Full redraw, 120 redraws/s | **0.246** (0.230–0.273) | 0.644 (0.509–1.088) |
| Log output, 6,000 lines/s | 0.766 (0.538–0.960) | **0.685** ◇ (0.545–1.066) |

| 95th percentile reply (ms) | Kade | Ghostty |
| --- | ---: | ---: |
| Sparse pane, 120 edits/s | **0.542** ◇ (0.401–1.555) | 1.247 (0.723–2.559) |
| Full pane, 120 edits/s | **0.416** ◇ (0.261–2.308) | 2.292 (0.783–2.721) |
| Full redraw, 60 redraws/s | **1.808** (1.412–2.130) | 4.362 (4.272–5.419) |
| Full redraw, 120 redraws/s | **1.534** (0.928–3.334) | 3.927 (3.817–4.457) |
| Log output, 6,000 lines/s | **3.602** (2.004–3.723) | 5.211 (4.743–5.815) |

| CPU time (ms) | Kade | Ghostty |
| --- | ---: | ---: |
| Sparse pane, 120 edits/s | 456 (428–491) | **420** ◇ (418–438) |
| Full pane, 120 edits/s | 634 (614–687) | **435** (386–439) |
| Full redraw, 60 redraws/s | 623 (568–669) | **507** (447–528) |
| Full redraw, 120 redraws/s | 861 (791–920) | **699** (683–745) |
| Log output, 6,000 lines/s | **704** ◇ (689–715) | 749 (712–816) |

| GPU time (million counter units) | Kade | Ghostty |
| --- | ---: | ---: |
| Sparse pane, 120 edits/s | **122.1** (104.7–129.7) | 165.9 (146.8–188.2) |
| Full pane, 120 edits/s | **180.0** ◇ (143.2–199.8) | 193.9 (172.5–216.0) |
| Full redraw, 60 redraws/s | **109.0** (98.9–115.9) | 140.4 (128.2–157.5) |
| Full redraw, 120 redraws/s | **173.2** ◇ (166.6–181.1) | 182.1 (174.1–228.2) |
| Log output, 6,000 lines/s | **110.7** ◇ (104.1–115.2) | 123.8 (114.6–135.6) |

Kade had the shortest median reply in four of the five workloads and the shortest 95th percentile reply in all five. Ghostty used the least CPU time in four. Kade had the lowest GPU median in all five, but the ranges overlapped in three. These tests do not measure the time from a key press to a visible change.

### Trace one Mac window

Use the release build with `frame-trace` to measure input, drawing, and frame submission on your Mac. The trace contains event types and times. It excludes key values and terminal text.

```sh
trace=$(mktemp -t kade-trace)
KADE_UI_TRACE="$trace" nix develop .#test --command cargo run --locked --release -p kade-desktop --features frame-trace --bin kade-desktop -- --local
```

Scroll through output, resize a split, then quit Kade. The file at `$trace` contains one JSON record per line. Times use the same monotonic clock and are in nanoseconds.

- For an `input` record, subtract `start` from `end` to get the dispatch time.
- For a `frame` record, subtract `draw_start` from `draw_end` to get the GPUI draw time.
- If `dirty` is present, subtract it from `submit_end` to include the wait for a frame and the call that submits it to macOS. The display can show the frame later.

Several inputs can share one frame. Check for `lost` records before you use the data.

## Product checks

Linux CI runs each interaction once in `desktop_responsiveness`. It checks that the expected frame appears within two seconds and that the initial display returns after the action. This detects a stalled interface. Use the release build below to measure frame times.

Measure GPUI input dispatch and drawing in the Linux release build. A private 240 Hz Wayland compositor checks that each interaction has the expected visual result.

```sh
nix develop .#tools --command just measure-frame-latency
```

The suite checks menus and text fields, PTY echo, clipboard paste, terminal selection and scrollback, font size, pane and tab creation and switching, shell exit, pane zoom, divider drag and release, narrow window layout, and picker response during sustained output. Every sample checks the original state and waits for the expected visual change. The six samples per interaction exclude a warm-up run.

Each sample reports the slowest GPUI draw, the total time in GPUI input dispatch, and the time from input injection to the first captured frame that passes the pixel check. The benchmark reports percentiles for draw time and time to capture. It counts the samples whose draws fit within the 4.17 ms frame interval. Select a group with `KADE_FRAME_GROUP=chrome`, `terminal`, `workspace`, or `busy`, and pass a sample count to `just measure-frame-latency`.

On Linux, the benchmark also records renderer submissions and Wayland presentation feedback when the compositor supplies it. Use the submission ID to match a presentation or discard to its renderer record. The first presentation after an input can show unrelated terminal output. Use the pixel check to identify the requested result.

Draw time covers GPUI's layout and scene construction. Time to capture also includes the test driver, waits between events, the compositor, screen capture, and any required shell response. The capture time cannot establish when a physical display shows the change. Input dispatch can include synchronous work such as accessing the clipboard, saving a snapshot, or drawing. Report dispatch and draw times separately because they can overlap. During sustained output, a sample can include draws that update the terminal as well as the requested UI change.

By default, both Kade and the headless compositor use software rendering. To use a GPU, set `KADE_FRAME_RENDER_NODE` to its DRM render node and `KADE_FRAME_VULKAN_ICD` to its Vulkan ICD JSON path. The same settings apply to both clients in `just test-soak`. Set both variables or leave both unset. The test prints the selected renderer before it starts each desktop. Compare runs on the same machine with the same renderer.

The default run allows 1.1 seconds between samples so GPUI has time to stop submitting frames after a burst of input. Set `KADE_FRAME_CADENCE=burst` to exercise inputs while GPUI keeps submitting frames. Record the cadence with each result.

Use a physical 120 Hz display to verify that local input appears in the next frame. Compare rendering to the compositor's presentation timestamps and check for missed refreshes. Measure remote shell echo separately from local input feedback.

For a code review, attach the failing case and the passing result. Reviewers check whether the invariant and test describe the user's intent. Let the checks enforce the rules that have a mechanical answer. [Lauren Tan's verification talk](https://www.youtube.com/watch?v=O_zcc6Xl12g)
