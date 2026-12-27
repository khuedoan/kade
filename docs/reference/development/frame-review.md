# Review native frames

The visual test checks landmarks on every run. It embeds eight reviewed images.
Each platform and theme has its own 1× Find and floating pane images. These come
from the native 1136 × 536 scene at seed 0, with Fira Mono at 14 px and blinking
off. The reference machines were Apple silicon with Metal and ARM Linux with
Mesa lavapipe. Both platforms use the same layout and terminal marker positions. Window
controls and system fonts can differ. The Linux references were captured
with seed 0 on ARM Linux with Mesa lavapipe from the shared desktop design
based on `1301b901`. They cover the new neutral palette, sidebar footer
and pane controls.

## Capture and replay

From the repository root, capture to an empty folder with the native renderer.

```sh
frames=$(mktemp -d)
SEED=0 KADE_FRAME_DIR="$frames" cargo test --locked -p kade-desktop --features visual-tests --test visual
```

Replay a saved folder on either platform. Set the platform to the **source**
of the PNGs. This path returns before opening a window or creating a renderer.

```sh
KADE_FRAME_REPLAY="$frames" KADE_FRAME_PLATFORM=macos cargo test --locked -p kade-desktop --features visual-tests --test visual
```

Use `linux` for Linux captures. Set `KADE_FRAME_CASE=light-125` to inspect one
case. Omit it to check both themes at 100, 125, 150 and 200 percent.
Replay checks the 167 selected images. Only a native run tests the intermediate
refreshes, atlas allocation, dispatch, PTY requests and the simulated clock.

## Decide whether a change is intentional

- Compare the saved and current images side by side at their original size.
  Inspect the title buttons, sidebar, borders, Find placement and terminal text.
- The gate checks terminal positions in device pixels at all four scales.
  At 1× it also compares the top controls, sidebar footer, active pane buttons
  and a horizontal strip across the workspace. It skips system text and allows at most eight
  levels per channel for rasterization. The exact same-run checks for idle
  redraws, dock, zoom, cursor geometry and movement have no pixel tolerance.
- Inspect the action, seed and first failed refresh in the saved trace when a
  transient fails. Its action folder has five neighboring or comparison images.
  The trace uses simulated time. It cannot prove delivery on a physical display.
- For an intended change, provide before and after images for independent
  review. Record the tested build, platform and reason. Replace only approved
  PNGs from that run and update affected landmarks. Run the full native matrix
  again. Capture and replay never update the reviewed files.
