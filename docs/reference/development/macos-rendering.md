# Kade and GPUI on macOS

The macOS and Apple patches apply to the
published GPUI 0.3.0 crates, revision
[531fd5d](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9).
The Cargo patches in both workspaces keep the renderer versions the same.
Keep the upstream Apache license with each source.

## Metal drawables

The macOS 14 view display link uses the worker and one-request mailbox from
[GPUI 728](https://github.com/zed-industries/gpui/pull/728), revision
`9fa0bf8e`. The 0.3 scheduler needs a separate worker task to set thread
priority. A new request can wait up to 2 ms once. A resize transaction
must get the correct size. Return the spare drawable at idle or when the
display link stops. Older systems keep the synchronous path.

Use the worker on demand by default. With two drawables a speculative request
can take the last available drawable. In two Mac trials the worker acquired
136 unused drawables with prefetch, and none on demand. With synchronous
acquisition each trial blocked the main thread for over 8 ms once.
Set `GPUI_METAL_ACQUISITION` to `synchronous` for the original path,
`background` for upstream prefetch or `on-demand` for the default.
Use the [Mac measurement](macos-measurement.md)
to compare modes on a single release build.

[GPUI 731](https://github.com/zed-industries/gpui/pull/731), revision
`373f140b`, changes the public platform trait. Keep that trait compatible with
0.3.0 and the Linux backend. The Mac window owns the result of each attempt.
Only a submission counts as a present for the frame scheduler. If a drawable
is pending, wake the display link and request presentation of the latest
scene on its next tick. A failed request ends the attempt. The GPUI journal
records the platform call and cannot establish display time.

## Display changes

AppKit can send several events for the same display change. The window
discards the old link and queues one check of the final screen and scale.
If there is no screen, the window waits for the next attachment, visibility
or screen event. A previous Metal call can finish after the screen changes.
It must release the old drawable before the new link can request a frame.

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
