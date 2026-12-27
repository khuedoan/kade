# Mac input and presentation test

Use a release build on an awake Mac. Leave the test window visible. Use a new
output folder for each run. Use `--scale 1` on a standard display. The default
is 2. Use the same scale and refresh setting for both builds.

```sh
nix develop .#test
python3 benches/macos/test_report.py
python3 benches/macos/measure.py --output target/metal-first
python3 benches/macos/measure.py --replay --output target/metal-first
```

The command builds the Metal example. It uses one GPUI window, a temporary
home, 16 tabs and an in-memory host. It never opens a user session. An
independent display link keeps the refresh counter active during idle time.
The first key follows at least 1.1 seconds of idle time. A separate case
delivers unrelated output below the first terminal row every 4 ms. There are
also tests for scrolling, a 24 ms stall, zoom, floating panes, a split drag,
rapid reversal, window resize and the tab overview.

Use `--mode synchronous`, `--mode background` and `--mode on-demand` with
the default two drawables. Repeat in reverse order. The background mode
prefetches the next drawable. The on-demand worker starts a request at draw
time. Try `--drawables 3` in a separate comparison. Keep `--samples` the same
in each run. Read `build.json` to check the source, executable hash, machine
model and compiler. Keep the host, display and power settings constant.

## Read the results

- `steps.json` contains the ordered workload and the observation intervals.
  The test driver checks the terminal input and each resulting layout.
- `trace.jsonl` contains GPUI input, paint and draw events, Metal requests,
  command submissions, GPU times and feedback. All timestamps are in ns.
  The input time starts at GPUI dispatch. The test injects GPUI events. It
  excludes hardware input delay, AppKit event routing and the remote network.
- `samples.csv` links each action to its dispatch IDs and the earliest
  matching drawable. A scene marker identifies the draw. A separate readback
  checks the changed terminal row, pane boundary or overview against a
  reference cycle. The same action must produce the same signature.
  The key response must contain three times as much green as the output
  response. For a group of pointer events the last position is authoritative.
- `report.json` separates work time, presentation and verified refreshes.
  It includes median, p95, p99 and worst times. The normal workload summary
  excludes only the deliberate stall. The foreground wait for a drawable
  differs from the whole worker operation. These durations can overlap.
  `no_submission_by_budget` counts responses that have no matching
  submission within 4.17 ms, including those that have no frame at all.

A skipped drawable with a zero Metal timestamp has no reliable presentation
time. A later matching frame cannot establish the first response. The test
also leaves gaps, missing timestamps and uncertain clock boundaries unverified.
A refresh requires a matching sequence of observed display ticks through the
first visible change. An elapsed time of 4.17 ms alone cannot prove it.

Use `--require-120hz` on the physical 120 Hz display. Replay uses the
original trace and requires no new capture.

```sh
python3 benches/macos/measure.py --output target/metal-first --replay --require-120hz
```

Each normal response must match the next observed refresh with an interval
of 8.33 ms within the 100 µs clock margin. A missing timestamp, an uncertain
tick, a late response or a different cadence fails the gate. Read `late`
and `unverified_refresh` separately. On adaptive displays, `next_refresh`
also reports the observed sequence at other rates. State the panel and
refresh setting. Metal feedback cannot measure the panel's optical response.

The 4.17 ms software budget stays the same for all displays. `draw_over_budget`
counts long draws. `unverified_draw` counts missing draw durations.
`no_submission_by_budget` includes frames with no matching submission.
The optional `--require-240hz` checks physical 240 Hz delivery separately.
Keep the pointer still during the run. The test places the window away from
the pointer if a resize would cross it and the display has room.

## Independent observation

On macOS 15 or later, add `--observe-window` for a separate verification
run. Grant Screen Recording access to the invoking terminal if needed. The
observer reads only the benchmark process's window. It records frame IDs,
color counts, dimensions and timing in `window.csv`. It disables audio and
microphone capture. It saves no screen images. A scaled or incomplete marker,
including during resize, is unverified. The first sample time is independent
of the Metal presentation clock. The sample can arrive before scanout.

The marker, readback, refresh observer and screen capture each add work.
Use the same options for both sides. A normal Kade build has no readback or
capture. Run the separate native terminal tests with `just test-window` to
check the PTY and recovery after a forced delay.
