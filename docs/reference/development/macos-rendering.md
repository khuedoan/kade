# Kade and GPUI on macOS

Nix builds the [pinned GPUI workspace](build.md#physical-shortcut-events).
The app and benchmarks share the same Metal renderer.

## Metal drawables

On macOS 14 and later, GPUI uses a worker to acquire a drawable for the
view display link. A new request can wait up to 2 ms once. A resize
transaction must get the correct size. Older systems use synchronous
acquisition.

Use the worker on demand by default. With two drawables a speculative request
can take the last available drawable. In two Mac trials the worker acquired
136 unused drawables with prefetch, and none on demand. With synchronous
acquisition each trial blocked the main thread for over 8 ms once.
Set `GPUI_METAL_ACQUISITION` to `synchronous` for the original path,
`background` for upstream prefetch or `on-demand` for the default.
Use the [Mac measurement](macos-measurement.md)
to compare modes on a single release build.

GPUI returns `DrawOutcome::Deferred` while a drawable is pending. It keeps
the latest scene for the next frame. The GPUI journal records the platform
call. Use the presentation trace to measure when the display shows the frame.

## Display changes

GPUI handles missing displays and rebuilds the view display link when a
window becomes visible again. Kade keeps the selected fractional rate on
fixed displays and the fastest available rate on variable refresh displays.

Run `just check-display` in the tools shell for the screen, scale, rate and
delivery tests. On a Mac with Metal, `just check-metal` also checks the
two-drawable layer and the worker race. The live `just test-window` recipe
runs the Metal checks first. Physical sleep and monitor changes require
a separate hardware test.

On a GPUI update, compare these changes with upstream before removing
the patches.

## Presentation trace

The optional `presentation-trace` feature adds Metal command completion,
presentation, acquisition and display-link events. The application must
subscribe before it opens its test window. Use one window per run. Drawable
IDs are local to a layer and can start at zero. Join CPU, GPU and presentation
events by attempt ID. Record a zero Metal timestamp as a skipped drawable.
It cannot prove that a window update was lost. ScreenCaptureKit saw two such
updates after idle. Keep those times unverified. A missing time can also
indicate clock uncertainty.

Pixel checks turn off framebuffer-only mode and copy selected regions into
shared buffers. The optional refresh observer creates an independent display
link for the same view. It records ticks during idle without asking GPUI to
draw. Both options affect measurement cost. Keep the same settings on both
sides of a comparison. Normal application builds omit these hooks.
