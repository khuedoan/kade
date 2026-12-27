# Desktop interaction tests

Start at the command, pointer action or key press. Identify the state owner and the visible result. Reproduce the issue on the smallest test surface that can observe it.

- Use the Rust tests beside a state owner for deterministic logic.
- Use `crates/desktop/src/scene/` to drive the real view with a simulated host. Inspect the layout and the bytes sent to each pane. Include the frame before a delayed reply.
- Use `crates/desktop/tests/desktop-e2e/` for Wayland input, clipboard, process and connection tests.
- Use `just test-frames` for native paint and replay. Follow the [frame review procedure](frame-review.md) before changing a reference image.

## Reproduce a scheduling failure

Record the test name and the failing seed. Use the test shell from the repository root.

```sh
SEED=12 ITERATIONS=1 nix develop .#test --command cargo test --locked -p kade-desktop --features visual-tests --lib find_follows_the_width_threshold_in_both_directions
```

Replace the seed and filter with the failing case. Check the number of tests that ran. Reproduce with one iteration before increasing the count. Keep the seed fixed while you trace which task owns the next update.

Wait for an observable state change. If the scheduler stalls, check for outstanding tasks, fake clock timers, lost wakeups and handles that keep an event sender alive. Keep real I/O out of deterministic scene tests.

Run `nix develop .#tools --command just check-interactions` after the fix. For an OS integration change, run the relevant native or Linux test as well.

## Check rejected splits

Run the `managed_split` tests with the `visual-tests` feature. The tests drive the
split action, catalog updates, and replies through the desktop event handler.

Inspect the frame after the rejection and before the old viewer event. The
failed pane must leave the layout before the next write starts. The visible
layout must keep changes already confirmed by the host. A duplicate reply
must leave the next launch and its focus in place.

If the host placed the pane and moved it to another session, the catalog
identifies its current owner. The desktop uses a new viewer for that process
and discards input queued on the failed viewer. A later event from the old
viewer must leave the current pane in place.
